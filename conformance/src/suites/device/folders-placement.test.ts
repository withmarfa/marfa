import {
  appendFileSync,
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { describe, it, expect, afterEach, vi } from "vitest";
import {
  answers,
  copyItemEvent,
  copyLiveReplay,
  edgeEvent,
  refusal,
  copyReplay,
  typeCatalog,
  wireEdge,
  wireItem,
} from "../../device/marfa-answers.js";
import {
  KEY,
  acceptUploads,
  folderHarness,
  folderItem,
  hashOf,
  requireBinary,
  scriptBlob,
  scriptFolderItem,
  scriptHydration,
} from "./harness.js";
import {
  CliFolder,
  type FolderSettings,
  type PushReport,
} from "../../device/cli-adapter.js";
import { ScriptedServer, StreamFeed } from "../../device/scripted-server.js";
import {
  CONFLICTED_COPY_TAG,
  FolderDoor,
  type DoorItem,
} from "../../device/folder-door.js";
import type { FolderHarness } from "./harness.js";
import { writeSteadily } from "../../device/steady-writer.js";
import type {
  Answer,
  RecordedRequest,
  Responder,
} from "../../device/scripted-server.js";
import type {
  WireEdgeOptions,
  WireItemOptions,
} from "../../device/marfa-answers.js";
import {
  checkedThenCaught,
  EdgeDoor,
  isContentWrite,
  isFormOnly,
  onCaseSensitiveVolume,
  idIn,
  itemVerdicts,
  put,
  read,
  saveAtomically,
  scriptFolderWrites,
  sentCreates,
  sentTitles,
  sentUpdates,
} from "./folders.shared.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { withFault } from "../../utils/device-faults.js";

const DOC_NAMES = ["notes.md", "NOTES.MD", "Notes.Markdown", "Notes.TXT"];
const MARKDOWN_NAMES = DOC_NAMES.filter(
  (name) => !name.toLowerCase().endsWith(".txt"),
);

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

describe("where a file sits", () => {
  interface Placed {
    id: string;
    title: string;
    type?: string;
    properties?: Record<string, unknown>;
    path?: string;
    tags?: string[];
    state?: string;
  }

  async function placedHarness(
    label: string,
    notes: Placed[],
    settings?: FolderSettings,
    door?: (door: FolderDoor) => void,
  ): Promise<{
    harness: FolderHarness;
    edges: EdgeDoor;
    held: Map<string, DoorItem>;
  }> {
    const edges = new EdgeDoor();
    const rows = notes.map((note) => ({
      item: {
        id: note.id,
        type: note.type ?? "core.note",
        properties: note.properties ?? {
          title: note.title,
          body: `${note.title}\n`,
        },
        ...(note.state === undefined ? {} : { state: note.state }),
      } as WireItemOptions,
      tags: note.tags,
    }));
    const byType: Record<string, typeof rows> = {};
    for (const row of rows) {
      const type = row.item.type ?? "core.note";
      (byType[type] ??= []).push(row);
    }
    const made = await folderHarness(label, {
      settings,
      items: byType,
      hydrate: false,
      events: [edges.stream()],
    });
    notes.forEach((note, at) => {
      if (note.path === undefined) return;
      const edge: WireEdgeOptions = {
        id: randomUUID(),
        from_id: note.id,
        to_id: made.settings.id,
        edge_type: "in-folder",
        properties: { path: note.path },
      };
      edges.hold(edge);
      rows[at]!.item.edges = {
        "in-folder": {
          data: [wireEdge(edges.edges.get(edge.id)!)],
          next_cursor: null,
        },
      };
    });
    const held = scriptFolderWrites(made, { edges, door });
    const hydrated = await made.folder.hydrate();
    if (!hydrated.ok) {
      await made.stop();
      throw new Error(
        `the fixture could not hydrate: ${JSON.stringify(hydrated)}`,
      );
    }
    return { harness: made, edges, held };
  }

  function anotherMac(
    harness: FolderHarness,
    label: string,
  ): Promise<FolderHarness> {
    return folderHarness(label, {
      sharing: { server: harness.server, key: "another-mac-key" },
      folder: harness.settings,
    });
  }

  it("places an item where its in-folder edge says, on every Mac", async () => {
    const id = "01a00000-0000-7000-8000-0000000016a1";
    const placed = await placedHarness("placement-every-mac", [
      { id, title: "Plan", path: "Projects/Plan.md" },
    ]);
    harness = placed.harness;
    second = await folderHarness("placement-other-mac", {
      sharing: { server: harness.server, key: "another-mac-key" },
      folder: harness.settings,
    });
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
      expect(
        existsSync(join(mac.dir, "Projects", "Plan.md")),
        "the file is not where its item's in-folder edge says, so each Mac lays the folder out its own way",
      ).toBe(true);
      expect(existsSync(join(mac.dir, "Plan.md"))).toBe(false);
    }

    mkdirSync(join(harness.dir, "Archive"));
    renameSync(
      join(harness.dir, "Projects", "Plan.md"),
      join(harness.dir, "Archive", "Plan.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(placed.edges.placements(harness.settings.id).get(id)).toBe(
      "Archive/Plan.md",
    );
    const followed = await second.folder.push();
    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    if (!followed.ok) return;
    expect(followed.value.pull?.moved).toBe(1);
    expect(
      existsSync(join(second.dir, "Archive", "Plan.md")),
      "a move on one Mac did not reach the other, so the two lay the folder out differently from then on",
    ).toBe(true);
    expect(existsSync(join(second.dir, "Projects", "Plan.md"))).toBe(false);
  });

  it("moves a file to the placement another client gave its item, at a pull alone", async () => {
    const id = "01a00000-0000-7000-8000-0000000016a2";
    const placed = await placedHarness("placement-pull-catches-up", [
      { id, title: "Plan", path: "Plan.md" },
    ]);
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    // The witness: the file is where its item was placed, and the move is still to come.
    expect(existsSync(join(harness.dir, "Plan.md"))).toBe(true);

    placed.edges.relocate(id, harness.settings.id, "Moved/Plan.md");
    const pulled = await harness.folder.pullCatchingUp();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      existsSync(join(harness.dir, "Moved", "Plan.md")),
      "a pull left the file where its item was placed before another client moved it",
    ).toBe(true);
    expect(existsSync(join(harness.dir, "Plan.md"))).toBe(false);
    expect(pulled.value.moved).toBe(1);
  });

  it("follows another Mac's move of a note whatever tags it carries", async () => {
    const plain = "01a00000-0000-7000-8000-0000000016f8";
    const tagged = "01a00000-0000-7000-8000-0000000016f9";
    const placed = await placedHarness("placement-every-mac-tagged", [
      { id: plain, title: "Plain", path: "Projects/Plain.md" },
      {
        id: tagged,
        title: "Tagged",
        path: "Projects/Tagged.md",
        tags: ["placement_due", "copy_of"],
      },
    ]);
    harness = placed.harness;
    second = await folderHarness("placement-other-mac-tagged", {
      sharing: { server: harness.server, key: "another-mac-key" },
      folder: harness.settings,
    });
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }

    mkdirSync(join(harness.dir, "Archive"));
    for (const name of ["Plain", "Tagged"]) {
      renameSync(
        join(harness.dir, "Projects", `${name}.md`),
        join(harness.dir, "Archive", `${name}.md`),
      );
    }
    expect((await harness.folder.push()).ok).toBe(true);
    const followed = await second.folder.push();
    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    if (!followed.ok) return;
    expect(
      followed.value.pull?.moved,
      "the move of a note whose tags share a name with the folder's own bookkeeping did not reach the other Mac",
    ).toBe(2);
    for (const name of ["Plain", "Tagged"]) {
      expect(existsSync(join(second.dir, "Archive", `${name}.md`))).toBe(true);
      expect(existsSync(join(second.dir, "Projects", `${name}.md`))).toBe(
        false,
      );
    }
  });

  it("counts as put back a file a restore wrote where another Mac moved it while the removal waited", async () => {
    const notes = [0, 1, 2, 3, 4, 5].map((n) => ({
      id: `01a00000-0000-7000-8000-0000000016c${String(n)}`,
      title: `Note ${String(n)}`,
      path: `Note ${String(n)}.md`,
    }));
    const placed = await placedHarness("placement-restore-moved", notes, {
      query: { types: ["core.note"] },
      defaults: { type: "core.note" },
      removal_threshold: { files: 2, fraction: 0.25 },
    });
    harness = placed.harness;
    second = await anotherMac(harness, "placement-restore-moved-second");
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }
    for (let n = 0; n < 3; n += 1) {
      rmSync(join(harness.dir, `Note ${String(n)}.md`));
    }
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(3);

    mkdirSync(join(second.dir, "Archive"));
    renameSync(
      join(second.dir, "Note 0.md"),
      join(second.dir, "Archive", "Note 0.md"),
    );
    expect((await second.folder.push()).ok).toBe(true);
    expect(placed.edges.placements(harness.settings.id).get(notes[0]!.id)).toBe(
      "Archive/Note 0.md",
    );

    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const restored = await harness.folder.restore();
    expect(restored.ok, JSON.stringify(restored)).toBe(true);
    if (!restored.ok) return;
    // The witness: the restore wrote the file where it now sits.
    expect(existsSync(join(harness.dir, "Archive", "Note 0.md"))).toBe(true);
    expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
    expect(
      restored.value.not_written_back,
      "a file the restore wrote where its item now sits was listed as not written back",
    ).toEqual([]);
    expect(restored.value.put_back).toBe(3);
  });

  it("places a new item from elsewhere under its type's first placement", async () => {
    const note = "01a00000-0000-7000-8000-0000000016b1";
    const bookmark = "01a00000-0000-7000-8000-0000000016b2";
    harness = await folderHarness("placement-first", {
      settings: {
        query: { types: ["core.note", "core.bookmark"] },
        first_placement: { "core.note": "Notes/" },
      },
      items: {
        "core.note": [
          { item: { id: note, properties: { title: "An idea", body: "x\n" } } },
        ],
        "core.bookmark": [
          {
            item: {
              id: bookmark,
              type: "core.bookmark",
              properties: { title: "A link", body: "y\n" },
            },
          },
        ],
      },
    });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      existsSync(join(harness.dir, "Notes", "An idea.md")),
      "a note made elsewhere did not go under the first placement its type names",
    ).toBe(true);
    expect(
      existsSync(join(harness.dir, "A link.md")),
      "a type with no first placement did not go at the root by its title",
    ).toBe(true);
    expect(pulled.value.placed).toBe(2);

    expect((await harness.folder.push()).ok).toBe(true);
    expect(edges.placements(harness.settings.id)).toEqual(
      new Map([
        [note, "Notes/An idea.md"],
        [bookmark, "A link.md"],
      ]),
    );
  });

  it("sends only the placement for a move under the same name", async () => {
    harness = await folderHarness("placement-rename");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    put(harness, "draft.md", "---\ntitle: Draft\n---\nwords\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = idIn(harness, "draft.md") ?? "";
    expect(edges.placements(harness.settings.id).get(id)).toBe("draft.md");

    const before = harness.server.requests.length;
    mkdirSync(join(harness.dir, "Done"));
    renameSync(
      join(harness.dir, "draft.md"),
      join(harness.dir, "Done", "draft.md"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const sent = harness.server.requests.slice(before).filter(isContentWrite);
    expect(
      sent.map((request) => request.method),
      "a rename sent something other than one change to the file's placement",
    ).toEqual(["PATCH"]);
    expect(sent[0]?.pathname).toMatch(/^\/edges\//);
    // `device/write-names-fingerprint`: the placement names the fingerprint of the version it read.
    expect(JSON.parse(sent[0]?.body ?? "{}")).toEqual({
      properties: { path: "Done/draft.md" },
      version: 1,
      fingerprint: expect.stringMatching(/^1:[0-9a-f]{64}$/),
    });
    expect(edges.placements(harness.settings.id).get(id)).toBe("Done/draft.md");
    expect(existsSync(join(harness.dir, "Done", "draft.md"))).toBe(true);
    expect(existsSync(join(harness.dir, "draft.md"))).toBe(false);
  });

  it("writes the in-folder edge for a file made in the folder", async () => {
    harness = await folderHarness("placement-made-here");
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    put(harness, "Inbox/idea.md", "---\ntitle: Idea\n---\nfirst thought\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const [created] = sentCreates(harness);
    const placements = harness.server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/edges",
      )
      .map((request) => JSON.parse(request.body) as Record<string, unknown>)
      .filter((edge) => edge.edge_type === "in-folder");
    expect(
      placements,
      "a file made in the folder went without its placement, so no other Mac knows where it sits",
    ).toMatchObject([
      {
        from_id: created?.id,
        to_id: harness.settings.id,
        properties: { path: "Inbox/idea.md" },
      },
    ]);

    const text = read(harness, "Inbox/idea.md");
    expect(text).toContain(`marfa_id: ${String(created?.id)}`);
    expect(
      text,
      "the placement was written into the file, as a link to the folder's own settings",
    ).not.toContain(harness.settings.id);
    expect(text).not.toContain("in-folder");
  });

  it("places a checked-out file where it sits where its item has no placement, and moves no placement its item has", async () => {
    const [id, loose] = [
      "01a00000-0000-7000-8000-0000000016e1",
      "01a00000-0000-7000-8000-0000000016e2",
    ];
    const placed = await placedHarness("placement-checkout", [
      { id, title: "Plan", path: "Elsewhere/Plan.md" },
      { id: loose, title: "Loose" },
    ]);
    harness = placed.harness;
    put(harness, "Plan.md", `---\nmarfa_id: ${id}\ntitle: Plan\n---\nPlan\n`);
    put(
      harness,
      "Loose.md",
      `---\nmarfa_id: ${loose}\ntitle: Loose\n---\nLoose\n`,
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      placed.edges.placements(harness.settings.id).get(loose),
      "a file the person put in the folder was not placed where they put it",
    ).toBe("Loose.md");
    expect(idIn(harness, "Loose.md")).toBe(loose);
    expect(
      placed.edges.placements(harness.settings.id).get(id),
      "a file with no record moved its item's placement",
    ).toBe("Elsewhere/Plan.md");
  });

  it.each([false, true])(
    "keeps the item of a renamed file that is still settling (replacement %s)",
    async (replacement) => {
      const id = "01a00000-0000-7000-8000-0000000016f1";
      const bytes = Buffer.from("initial file bytes");
      const placed = await placedHarness(
        "folder-rename-settling",
        [
          {
            id,
            title: "capture.bin",
            type: "core.file",
            path: "capture.bin",
            properties: {
              title: "capture.bin",
              blob_ref: hashOf(bytes),
              mime_type: "application/octet-stream",
            },
          },
        ],
        { query: { types: ["core.file"] } },
      );
      harness = placed.harness;
      scriptBlob(harness.server, bytes);
      acceptUploads(harness.server);
      expect((await harness.folder.pull()).ok).toBe(true);
      const moving = join(harness.dir, "renamed.bin");
      renameSync(join(harness.dir, "capture.bin"), moving);
      if (replacement) put(harness, "capture.bin", "different new file");
      const writing = writeSteadily(moving, 30);
      await writing.started;
      const watching = harness.folder.watchText();
      try {
        await vi.waitFor(
          () => expect(watching.stdout).toContain("still changing"),
          { timeout: 30000, interval: 100 },
        );
        await new Promise((resolve) => setTimeout(resolve, 12000));
        expect(watching.running(), watching.stderr).toBe(true);
        const deletes = harness.server.requests.filter(
          (r) => r.method === "DELETE" && r.pathname === `/items/${id}`,
        );
        expect(existsSync(moving)).toBe(true);
        expect(
          deletes,
          "the moved file is present and changing but its item was trashed",
        ).toEqual([]);
        const sentWhileChanging = sentUpdates(harness);
        const status = await harness.folder.status();
        expect(
          status.ok &&
            status.value.files.find((file) => file.path === "renamed.bin")
              ?.item_id,
        ).toBe(id);
        if (replacement) {
          const other =
            status.ok &&
            status.value.files.find((file) => file.path === "capture.bin")
              ?.item_id;
          expect(other).toEqual(expect.any(String));
          expect(other).not.toBe(id);
        }
        await writing.stop();
        expect(
          writing.neverSettled() ? sentWhileChanging : [],
          `a file still changing was sent (the writer's longest pause was ${String(writing.longestPause())} ms)`,
        ).toEqual([]);
        const settled = readFileSync(moving);
        scriptBlob(harness.server, settled);
        await vi.waitFor(
          () =>
            expect(sentUpdates(harness!)).toContainEqual(
              expect.objectContaining({
                id,
                body: expect.objectContaining({
                  properties: expect.objectContaining({
                    blob_ref: hashOf(settled),
                  }),
                }),
              }),
            ),
          { timeout: 30000, interval: 100 },
        );
        await vi.waitFor(
          () =>
            expect(placed.edges.placements(harness!.settings.id).get(id)).toBe(
              "renamed.bin",
            ),
          { timeout: 30000, interval: 100 },
        );
        expect(sentCreates(harness)).toHaveLength(replacement ? 1 : 0);
        rmSync(moving);
        await vi.waitFor(
          () =>
            expect(
              harness!.server.requests.some(
                (r) => r.method === "DELETE" && r.pathname === `/items/${id}`,
              ),
            ).toBe(true),
          { timeout: 30000, interval: 100 },
        );
      } finally {
        try {
          await writing.stop();
        } finally {
          await watching.stop();
        }
      }
    },
  );

  it.each(["empty", "unreadable"])(
    "keeps a renamed file's item while its bytes are %s",
    async (kind) => {
      const id = "01a00000-0000-7000-8000-0000000016f1";
      const bytes = Buffer.from("initial file bytes");
      const placed = await placedHarness(
        "folder-rename-unread",
        [
          {
            id,
            title: "capture.bin",
            type: "core.file",
            path: "capture.bin",
            properties: {
              title: "capture.bin",
              blob_ref: hashOf(bytes),
              mime_type: "application/octet-stream",
            },
          },
        ],
        { query: { types: ["core.file"] } },
      );
      harness = placed.harness;
      scriptBlob(harness.server, bytes);
      acceptUploads(harness.server);
      expect((await harness.folder.pull()).ok).toBe(true);
      const moving = join(harness.dir, "renamed.bin");
      renameSync(join(harness.dir, "capture.bin"), moving);
      if (kind === "empty") writeFileSync(moving, "");
      else chmodSync(moving, 0);
      try {
        const scanned = await harness.folder.scan();
        expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
        expect(scanned.ok && scanned.value.missing).toBe(0);
      } finally {
        chmodSync(moving, 0o600);
      }
      writeFileSync(moving, bytes);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(placed.edges.placements(harness.settings.id).get(id)).toBe(
        "renamed.bin",
      );
      expect(sentCreates(harness)).toEqual([]);
    },
  );

  it.each([true, false])(
    "keeps unread rename ownership over a replacement at the old path: %s",
    async (unread) => {
      const id = "01a00000-0000-7000-8000-0000000016f1";
      const bytes = Buffer.from("original bytes");
      const placed = await placedHarness(
        "folder-unread-owner",
        [
          {
            id,
            title: "capture.bin",
            type: "core.file",
            path: "capture.bin",
            properties: {
              title: "capture.bin",
              blob_ref: hashOf(bytes),
              mime_type: "application/octet-stream",
            },
          },
        ],
        { query: { types: ["core.file"] } },
      );
      harness = placed.harness;
      scriptBlob(harness.server, bytes);
      acceptUploads(harness.server);
      expect((await harness.folder.pull()).ok).toBe(true);
      const moving = join(harness.dir, "renamed.bin");
      renameSync(join(harness.dir, "capture.bin"), moving);
      if (unread) writeFileSync(moving, "");
      writeFileSync(join(harness.dir, "capture.bin"), "different new file");
      const scanned = await harness.folder.scan();
      expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      writeFileSync(moving, bytes);
      const after = await harness.folder.scan();
      const status = await harness.folder.status();
      expect(
        status.ok &&
          status.value.files.find((f) => f.path === "renamed.bin")?.item_id,
        JSON.stringify({ after, status }),
      ).toBe(id);
      expect(scanned.ok && scanned.value.updated, JSON.stringify(scanned)).toBe(
        0,
      );
      const other =
        status.ok &&
        status.value.files.find((file) => file.path === "capture.bin")?.item_id;
      expect(other).toEqual(expect.any(String));
      expect(other).not.toBe(id);
      expect(status.ok && status.value.files).toHaveLength(2);
    },
  );

  it("takes back an empty text file rendered from a missing body", async () => {
    const id = "01a00000-0000-7000-8000-0000000016f1";
    const placed = await placedHarness(
      "folder-empty-body",
      [
        {
          id,
          title: "empty",
          type: "core.event",
          path: "empty.txt",
          properties: { title: "empty" },
        },
      ],
      { query: { types: ["core.note", "core.event"] } },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(read(harness, "empty.txt")).toBe("");
    expect((await harness.folder.remove()).ok).toBe(true);
    expect((await harness.folder.add(harness.settings.id)).ok).toBe(true);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentCreates(harness), JSON.stringify(pushed)).toEqual([]);
    const status = await harness.folder.status();
    expect(
      status.ok && status.value.files.map((file) => [file.path, file.item_id]),
    ).toEqual([["empty.txt", id]]);
  });

  it("names the fingerprint of the generation a text note's file was written or sent at", async () => {
    const id = "01a00000-0000-7000-8000-0000000016fa";
    let door: FolderDoor | undefined;
    const placed = await placedHarness(
      "folder-text-record-base",
      [
        {
          id,
          title: "words",
          properties: { title: "words", body: "plain words\n" },
          path: "words.txt",
        },
      ],
      { query: { types: ["core.note"] } },
      (made) => {
        door = made;
      },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(read(harness, "words.txt")).toBe("plain words\n");
    const pulled = door!.wire(id).fingerprint;
    put(harness, "words.txt", "my words\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const answered = door!.wire(id).fingerprint;
    put(harness, "words.txt", "my words, again\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).map((update) => [
        update.body.version,
        update.body.fingerprint,
      ]),
      "an edit from a file with no version line named its base by version alone, or by another generation",
    ).toEqual([
      [1, pulled],
      [2, answered],
    ]);
    expect(placed.held.get(id)?.properties.body).toBe("my words, again\n");
  });

  it("takes back the files it holds by placement and bytes when it is added again over them", async () => {
    const [photo, paper, words, notes] = [
      "01a00000-0000-7000-8000-0000000016f1",
      "01a00000-0000-7000-8000-0000000016f2",
      "01a00000-0000-7000-8000-0000000016f3",
      "01a00000-0000-7000-8000-0000000016f4",
    ];
    const photoBytes = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x16, 0xf1,
    ]);
    const paperBytes = Buffer.from("%PDF-1.4\n%%EOF\n");
    const notesBytes = Buffer.from("plain text held as a file\n");
    const placed = await placedHarness(
      "placement-added-again",
      [
        {
          id: photo,
          title: "photo.png",
          type: "core.file.image",
          properties: {
            title: "photo.png",
            blob_ref: hashOf(photoBytes),
            mime_type: "image/png",
          },
          path: "Pictures/photo.png",
        },
        {
          id: paper,
          title: "paper.pdf",
          type: "core.file",
          properties: {
            title: "paper.pdf",
            blob_ref: hashOf(paperBytes),
            mime_type: "application/pdf",
          },
          path: "paper.pdf",
        },
        {
          id: words,
          title: "words",
          properties: { title: "words", body: "plain words\n" },
          path: "words.txt",
        },
        {
          id: notes,
          title: "notes.md",
          type: "core.file",
          properties: { title: "notes.md", blob_ref: hashOf(notesBytes) },
          path: "notes.md",
        },
      ],
      { query: { types: ["core.file", "core.file.image", "core.note"] } },
    );
    harness = placed.harness;
    acceptUploads(harness.server);
    for (const bytes of [photoBytes, paperBytes, notesBytes]) {
      scriptBlob(harness.server, bytes);
    }
    const first = await harness.folder.pull();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    expect(readFileSync(join(harness.dir, "Pictures", "photo.png"))).toEqual(
      photoBytes,
    );
    expect(readFileSync(join(harness.dir, "notes.md"))).toEqual(notesBytes);
    expect(read(harness, "words.txt")).toBe("plain words\n");

    expect((await harness.folder.remove()).ok).toBe(true);
    const added = await harness.folder.add(harness.settings.id);
    expect(added.ok, JSON.stringify(added)).toBe(true);
    // The witness: a new picture beside them is created.
    writeFileSync(
      join(harness.dir, "Pictures", "new.png"),
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x16, 0xf9]),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness),
      "a folder added again over its own files made a second item of each",
    ).toEqual(["new.png"]);
    expect(sentUpdates(harness)).toEqual([]);
    expect(
      readdirSync(join(harness.dir, "Pictures")).sort(),
      "the pull wrote the item again beside the file that already held it",
    ).toEqual(["new.png", "photo.png"]);
    expect(existsSync(join(harness.dir, "words (2).txt"))).toBe(false);
    expect(existsSync(join(harness.dir, "paper (2).pdf"))).toBe(false);
    expect(existsSync(join(harness.dir, "notes (2).md"))).toBe(false);
    expect(readFileSync(join(harness.dir, "notes.md"))).toEqual(notesBytes);

    for (const [id, title, properties] of [
      [
        photo,
        "photo.png",
        { blob_ref: hashOf(photoBytes), mime_type: "image/png" },
      ],
      [words, "words", { body: "plain words\n" }],
    ] as const) {
      placed.edges.events.push(
        copyItemEvent(
          String(placed.edges.events.length + 2),
          "item.trashed",
          wireItem({
            id,
            type: id === photo ? "core.file.image" : "core.note",
            state: "trashed",
            properties: { title, ...properties },
          }),
        ),
      );
    }
    const trashed = await harness.folder.push();
    expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
    if (!trashed.ok) return;
    expect(
      [trashed.value.pull?.removed, trashed.value.pull?.kept],
      "a file taken back by its bytes was kept as the person's when its item was trashed",
    ).toEqual([2, 0]);
    expect(existsSync(join(harness.dir, "Pictures", "photo.png"))).toBe(false);
    expect(existsSync(join(harness.dir, "words.txt"))).toBe(false);
  });

  it("bases the first save of a file taken back by placement and bytes on the version and fingerprint of the item it matched", async () => {
    const id = "01a00000-0000-7000-8000-0000000016f7";
    let door: FolderDoor | undefined;
    const placed = await placedHarness(
      "placement-added-again-base",
      [
        {
          id,
          title: "words",
          properties: { title: "words", body: "plain words\n" },
          path: "words.txt",
        },
      ],
      { query: { types: ["core.note"] } },
      (made) => {
        door = made;
      },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(read(harness, "words.txt")).toBe("plain words\n");
    expect((await harness.folder.remove()).ok).toBe(true);
    const added = await harness.folder.add(harness.settings.id);
    expect(added.ok, JSON.stringify(added)).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness), "taking the file back sent an edit").toEqual(
      [],
    );
    const matched = door!.wire(id).fingerprint;
    expect(typeof matched).toBe("string");
    put(harness, "words.txt", "my words\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).map((update) => [
        update.body.version,
        update.body.fingerprint,
      ]),
      "the first save of a file taken back by its bytes named no base, or another",
    ).toEqual([[1, matched]]);
    expect(placed.held.get(id)?.properties.body).toBe("my words\n");
  });

  it("takes back by placement and bytes only an item its query holds", async () => {
    const [archived, kept] = [
      "01a00000-0000-7000-8000-0000000016f5",
      "01a00000-0000-7000-8000-0000000016f6",
    ];
    const placed = await placedHarness(
      "placement-added-again-left",
      [
        {
          id: archived,
          title: "gone",
          properties: { title: "gone", body: "" },
          path: "gone.txt",
          state: "archived",
        },
        {
          id: kept,
          title: "kept",
          properties: { title: "kept", body: "" },
          path: "kept.txt",
        },
      ],
      { query: { types: ["core.note"], state: ["active"] } },
    );
    harness = placed.harness;
    // An empty text file at each placement, which is each item's body: the witness is taken back, and the one whose item left by state is new.
    put(harness, "gone.txt", "");
    put(harness, "kept.txt", "");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentCreates(harness).length,
      "a file was taken as the file of an item its folder no longer holds",
    ).toBe(1);
    expect(sentUpdates(harness)).toEqual([]);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files
          .filter((file) => file.path !== "gone.txt")
          .map((file) => [file.path, file.item_id]),
    ).toEqual([["kept.txt", kept]]);
  });

  it("places a file whose placement another item holds beside it, and writes none where its placement is unsafe", async () => {
    const outside = tempFolder("marfa-folder-elsewhere-");
    // Placed in this order, so each edge is older than the next.
    const notes: Placed[] = [
      {
        id: "01a00000-0000-7000-8000-0000000016c1",
        title: "A",
        path: "Shared.md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c2",
        title: "B",
        path: "Shared (2).md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c3",
        title: "C",
        path: "Shared (2).md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c4",
        title: "D",
        path: "Shared.md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c5",
        title: "Hidden",
        path: ".hidden/c.md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c6",
        title: "Linked",
        path: "linked/d.md",
      },
      {
        id: "01a00000-0000-7000-8000-0000000016c7",
        title: "Climbing",
        path: "a/../e.md",
      },
    ];
    const placed = await placedHarness("placement-taken", notes);
    harness = placed.harness;
    symlinkSync(outside, join(harness.dir, "linked"));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    const layout = [
      "Shared.md",
      "Shared (2).md",
      "Shared (3).md",
      "Shared (4).md",
    ].map((name) => idIn(harness!, name));
    expect(
      layout,
      "items placed at one path were not each given a file, the older placement at the path and the next at the first free number beside it",
    ).toEqual(notes.slice(0, 4).map((note) => note.id));
    expect(existsSync(join(harness.dir, "Shared (2) (2).md"))).toBe(false);
    expect(pulled.value.beside).toBe(2);
    expect(
      [pulled.value.outside, readdirSync(outside)],
      "a placement leading out of what the folder reads was written",
    ).toEqual([3, []]);
    for (const name of [".hidden", "Hidden.md", "Linked.md", "e.md", "a"]) {
      expect(existsSync(join(harness.dir, name)), name).toBe(false);
    }

    expect((await harness.folder.push()).ok).toBe(true);
    const placements = placed.edges.placements(harness.settings.id);
    expect(
      notes.map((note) => placements.get(note.id)),
      "a placement moved beside was not recorded, or an unsafe one was changed",
    ).toEqual([
      "Shared.md",
      "Shared (2).md",
      "Shared (3).md",
      "Shared (4).md",
      ".hidden/c.md",
      "linked/d.md",
      "a/../e.md",
    ]);
    rmSync(outside, { recursive: true, force: true });
  });

  it("writes no file where its placement would make it another kind of file", async () => {
    const bytes = Buffer.from("bytes the server holds");
    const image = "01a00000-0000-7000-8000-0000000016h1";
    const note = "01a00000-0000-7000-8000-0000000016h2";
    const control = "01a00000-0000-7000-8000-0000000016h3";
    const placed = await placedHarness(
      "placement-unsuited",
      [
        {
          id: image,
          type: "core.file",
          title: "photo.png",
          properties: {
            title: "photo.png",
            blob_ref: hashOf(Buffer.from("not really a picture")),
            mime_type: "image/png",
          },
          path: "data.md",
        },
        { id: note, title: "Note", path: "picture.png" },
        { id: control, title: "Control", path: "notes/control.md" },
        {
          id: "01a00000-0000-7000-8000-0000000016h4",
          type: "core.file",
          title: "photo.png",
          properties: {
            title: "photo.png",
            blob_ref: hashOf(bytes),
            mime_type: "image/png",
          },
          path: "photo.data",
        },
        {
          id: "01a00000-0000-7000-8000-0000000016h5",
          type: "core.file",
          title: "blob",
          properties: { title: "blob", blob_ref: hashOf(bytes) },
          path: "blob.md",
        },
      ],
      { query: { types: ["core.note", "core.file"] } },
    );
    harness = placed.harness;
    scriptBlob(harness.server, bytes);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    // The witness: a placement of the item's own kind is written, and so
    // is one whose name names no MIME type, or whose item names none.
    expect(idIn(harness, "notes/control.md")).toBe(control);
    for (const name of ["photo.data", "blob.md"]) {
      expect(readFileSync(join(harness.dir, name)), name).toEqual(bytes);
    }
    expect(
      [
        pulled.value.unsuited,
        existsSync(join(harness.dir, "data.md")),
        existsSync(join(harness.dir, "picture.png")),
      ],
      "a placement wrote an item as another kind of file, which its next edit would send as that kind",
    ).toEqual([2, false, false]);
    const unsuited =
      "a file at the path would be another kind of file than the item";
    expect(
      pulled.value.flagged
        .filter((file) => file.flag === "unsuited")
        .sort((one, other) => one.path.localeCompare(other.path)),
      "the pull counted an item it did not write without naming it",
    ).toEqual([
      { path: "data.md", flag: "unsuited", reason: unsuited, item: image },
      { path: "picture.png", flag: "unsuited", reason: unsuited, item: note },
    ]);
    expect((await harness.folder.push()).ok).toBe(true);
    const placements = placed.edges.placements(harness.settings.id);
    expect([placements.get(image), placements.get(note)]).toEqual([
      "data.md",
      "picture.png",
    ]);
  });

  it("gives a path two Macs made a file at to the item placed there first, the same on every Mac", async () => {
    const edges = new EdgeDoor();
    harness = await folderHarness("placement-race-first", {
      events: [edges.stream()],
    });
    scriptFolderWrites(harness, { edges });
    second = await anotherMac(harness, "placement-race-second");
    put(harness, "Shared.md", "---\ntitle: Shared\n---\nfrom the first Mac\n");
    put(second, "Shared.md", "---\ntitle: Shared\n---\nfrom the second Mac\n");
    const layout = (mac: FolderHarness) =>
      readdirSync(mac.dir)
        .filter((name) => name.endsWith(".md"))
        .sort()
        .map((name) => [name, idIn(mac, name)]);
    expect((await harness.folder.push()).ok).toBe(true);
    const met = await second.folder.push();
    expect(met.ok, JSON.stringify(met)).toBe(true);
    if (!met.ok) return;
    expect([met.value.pull?.unwritten, met.value.pull?.beside]).toEqual([0, 1]);
    expect(layout(second).map(([name]) => name)).toEqual([
      "Shared (2).md",
      "Shared.md",
    ]);
    for (let round = 0; round < 3; round += 1) {
      for (const mac of [harness, second]) {
        const pushed = await mac.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      }
    }
    const first = sentCreates(harness).find(
      (sent) =>
        (sent.properties as Record<string, unknown>).body ===
        "from the first Mac\n",
    )?.id;
    expect(
      layout(harness),
      "the two Macs did not settle on one file per item, the first placed at the path and the other beside it",
    ).toEqual([
      ["Shared (2).md", expect.any(String)],
      ["Shared.md", first],
    ]);
    expect(
      layout(second),
      "the two Macs lay the folder out differently",
    ).toEqual(layout(harness));

    const before = harness.server.requests.filter(isContentWrite).length;
    for (const mac of [harness, second]) {
      expect((await mac.folder.push()).ok).toBe(true);
    }
    expect(
      harness.server.requests.filter(isContentWrite).length,
      "the Macs went on writing after they agreed",
    ).toBe(before);
    expect(layout(second)).toEqual(layout(harness));
  });

  it("follows another Mac's move of the same file, giving its own way", async () => {
    const id = "01a00000-0000-7000-8000-0000000016f1";
    const placed = await placedHarness("placement-moves-race", [
      { id, title: "Plan", path: "Plan.md" },
    ]);
    harness = placed.harness;
    second = await anotherMac(harness, "placement-moves-race-second");
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }
    mkdirSync(join(harness.dir, "First"));
    renameSync(
      join(harness.dir, "Plan.md"),
      join(harness.dir, "First", "Plan.md"),
    );
    mkdirSync(join(second.dir, "Second"));
    renameSync(
      join(second.dir, "Plan.md"),
      join(second.dir, "Second", "Plan.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect((await second.folder.scan()).ok).toBe(true);
    expect((await second.folder.device().catchUp()).ok).toBe(true);
    const late = await second.folder.push();
    expect(late.ok, JSON.stringify(late)).toBe(true);
    if (!late.ok) return;
    expect((await harness.folder.push()).ok).toBe(true);
    for (const mac of [harness, second]) {
      expect(
        idIn(mac, "First/Plan.md"),
        "the Mac whose move came second kept its own, so the two stay apart",
      ).toBe(id);
      expect(existsSync(join(mac.dir, "Second", "Plan.md"))).toBe(false);
    }
    const queued = await second.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((row) => row.verdict === "blocked"),
    ).toEqual([]);
    expect(placed.edges.placements(harness.settings.id).get(id)).toBe(
      "First/Plan.md",
    );
    expect(late.value.drain.gave_way).toBe(1);
  });

  async function movedApart(
    label: string,
    id: string,
  ): Promise<{ harness: FolderHarness; edges: EdgeDoor }> {
    const placed = await placedHarness(label, [
      { id, title: "Plan", path: "Plan.md" },
    ]);
    harness = placed.harness;
    second = await anotherMac(harness, `${label}-second`);
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }
    mkdirSync(join(harness.dir, "First"));
    renameSync(
      join(harness.dir, "Plan.md"),
      join(harness.dir, "First", "Plan.md"),
    );
    mkdirSync(join(second.dir, "Second"));
    renameSync(
      join(second.dir, "Plan.md"),
      join(second.dir, "Second", "Plan.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect((await second.folder.scan()).ok).toBe(true);
    expect((await second.folder.device().catchUp()).ok).toBe(true);
    return placed;
  }

  async function blockedMoves(mac: FolderHarness): Promise<string[]> {
    const queued = await mac.folder.device().queue();
    expect(queued.ok).toBe(true);
    return queued.ok
      ? queued.value
          .filter(
            (row) =>
              row.verdict === "blocked" && row.reason === "conflict_unresolved",
          )
          .map((row) => row.id)
      : [];
  }

  it("finishes giving way at a later drain when the read it gives way from fails", async () => {
    const id = "01a00000-0000-7000-8000-0000000016r1";
    const placed = await movedApart("placement-give-way-later", id);
    // Every read of the item's edges fails while the second Mac's move is answered as stale.
    placed.edges.failListings = 1000;
    const failed = await second!.folder.push();
    expect(
      failed.ok,
      `a read the server could not answer failed the drain: ${JSON.stringify(failed)}`,
    ).toBe(true);
    if (!failed.ok) return;
    // The drain reached the server, so the read it gives way from was made.
    expect(failed.value.drain.unavailable).toBeNull();
    expect(failed.value.drain.gave_way).toBe(0);
    const stale = await blockedMoves(second!);
    expect(stale, "the server did not answer the move as stale").toHaveLength(
      1,
    );
    expect(
      failed.value.drain.verdicts.map((entry) => entry.id),
      "the drain lost the verdict of the move it could not give way from",
    ).toContain(stale[0]);
    expect(
      existsSync(join(second!.dir, "Second", "Plan.md")),
      "the copy moved without a read of the server's placement",
    ).toBe(true);

    placed.edges.failListings = 0;
    const later = await second!.folder.push();
    expect(later.ok, JSON.stringify(later)).toBe(true);
    if (!later.ok) return;
    expect(later.value.drain.gave_way).toBe(1);
    expect(await blockedMoves(second!)).toEqual([]);
    expect(idIn(second!, "First/Plan.md")).toBe(id);
    expect(existsSync(join(second!.dir, "Second", "Plan.md"))).toBe(false);
    expect(placed.edges.placements(harness!.settings.id).get(id)).toBe(
      "First/Plan.md",
    );
  });

  it.each([
    [404, "item_not_found"],
    [403, "type_not_permitted"],
  ])(
    "keeps a move it cannot give way from while the read is refused %i, and fails no drain",
    async (status, code) => {
      const id = `01a00000-0000-7000-8000-0000000016s${status === 404 ? 1 : 2}`;
      const placed = await movedApart(`placement-give-way-${status}`, id);
      const listings = () =>
        harness!.server.requests.filter(
          (request) =>
            request.method === "GET" &&
            request.pathname === `/items/${id}/edges`,
        ).length;
      placed.edges.listing = (source) =>
        source === id ? refusal(status, code, "Refused") : undefined;
      for (const drain of [1, 2]) {
        const before = listings();
        const pushed = await second!.folder.push();
        expect(
          pushed.ok,
          `drain ${drain} failed on a refused read: ${JSON.stringify(pushed)}`,
        ).toBe(true);
        if (!pushed.ok) return;
        expect(pushed.value.drain.gave_way).toBe(0);
        expect(listings(), `drain ${drain} did not read again`).toBeGreaterThan(
          before,
        );
        expect(
          await blockedMoves(second!),
          "the move was dropped without a read of the server's placement",
        ).toHaveLength(1);
        expect(existsSync(join(second!.dir, "Second", "Plan.md"))).toBe(true);
      }
      // The witness: once the read is answered, it gives way.
      placed.edges.listing = undefined;
      const answered = await second!.folder.push();
      expect(answered.ok && answered.value.drain.gave_way).toBe(1);
      expect(idIn(second!, "First/Plan.md")).toBe(id);
    },
  );

  it("keeps a move made after the one it gives way from", async () => {
    const id = "01a00000-0000-7000-8000-0000000016t1";
    const placed = await movedApart("placement-give-way-newer", id);
    placed.edges.failListings = 1000;
    expect((await second!.folder.push()).ok).toBe(true);
    expect(await blockedMoves(second!)).toHaveLength(1);
    placed.edges.failListings = 0;

    mkdirSync(join(second!.dir, "Third"));
    renameSync(
      join(second!.dir, "Second", "Plan.md"),
      join(second!.dir, "Third", "Plan.md"),
    );
    placed.edges.placing = (edge) =>
      edge.properties?.path === "Third/Plan.md"
        ? refusal(422, "validation_error", "Refused")
        : undefined;
    const pushed = await second!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.drain.gave_way).toBe(1);
    const queued = await second!.folder.device().queue();
    expect(
      queued.ok && queued.value.map((row) => [row.verdict, row.reason]),
      "giving way took the move made after the one the server answered",
    ).toEqual([["refused", "validation_error"]]);
    expect(placed.edges.placements(harness!.settings.id).get(id)).toBe(
      "First/Plan.md",
    );
  });

  it("reads for a placement it could not give way from again at most once a minute while watching", async () => {
    const id = "01a00000-0000-7000-8000-0000000016u1";
    const placed = await movedApart("placement-give-way-watch", id);
    const listings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${id}/edges`,
      ).length;
    placed.edges.listing = (source) =>
      source === id ? refusal(404, "item_not_found", "Refused") : undefined;
    const before = listings();
    const watching = second!.folder.watchText();
    try {
      // The witness: the watch read for the stale move, and was refused.
      await vi.waitFor(() => expect(listings()).toBeGreaterThan(before), {
        timeout: 20_000,
        interval: 100,
      });
      const first = listings();
      await new Promise((resolve) => setTimeout(resolve, 5_000));
      expect(
        watching.running(),
        `the watch ended, so no later pass could read: ${watching.stderr}`,
      ).toBe(true);
      expect(
        listings() - first,
        "a watch read again at every pass for a placement it could not give way from",
      ).toBe(0);
    } finally {
      await watching.stop();
    }
    expect(await blockedMoves(second!)).toHaveLength(1);
  });

  it("follows a move it heard of after the read it gives way from", async () => {
    const id = "01a00000-0000-7000-8000-0000000016q1";
    const placed = await placedHarness("placement-moves-behind", [
      { id, title: "Plan", path: "Plan.md" },
    ]);
    harness = placed.harness;
    second = await anotherMac(harness, "placement-moves-behind-second");
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }
    mkdirSync(join(harness.dir, "First"));
    renameSync(
      join(harness.dir, "Plan.md"),
      join(harness.dir, "First", "Plan.md"),
    );
    mkdirSync(join(second.dir, "Second"));
    renameSync(
      join(second.dir, "Plan.md"),
      join(second.dir, "Second", "Plan.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    const edge = [...placed.edges.edges.values()].find(
      (held) => held.from_id === id && held.edge_type === "in-folder",
    )!;
    const read = { ...edge, properties: { ...edge.properties } };
    mkdirSync(join(harness.dir, "Third"));
    renameSync(
      join(harness.dir, "First", "Plan.md"),
      join(harness.dir, "Third", "Plan.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect((await second.folder.scan()).ok).toBe(true);
    expect((await second.folder.device().catchUp()).ok).toBe(true);
    placed.edges.behind.set(edge.id, read);
    const late = await second.folder.push();
    expect(late.ok, JSON.stringify(late)).toBe(true);
    if (!late.ok) return;
    // The witness: it gave way, from the older read.
    expect(late.value.drain.gave_way).toBe(1);
    expect(placed.edges.behind.size).toBe(0);
    expect(
      idIn(second, "Third/Plan.md"),
      "giving way from an older read put back a placement the copy had already moved past",
    ).toBe(id);
    expect(existsSync(join(second.dir, "Second", "Plan.md"))).toBe(false);
    expect(existsSync(join(second.dir, "First", "Plan.md"))).toBe(false);
    expect(placed.edges.placements(harness.settings.id).get(id)).toBe(
      "Third/Plan.md",
    );
  });

  /** Another Mac hears of this Mac's new note after the note lands and before its placement does, so it places the note itself. */
  async function placedMeanwhile(label: string): Promise<EdgeDoor> {
    const placed = await placedHarness(label, []);
    harness = placed.harness;
    second = await anotherMac(harness, `${label}-second`);
    mkdirSync(join(harness.dir, "Work"));
    writeFileSync(join(harness.dir, "Work", "Plan.md"), "Written here\n");
    placed.edges.placing = () => refusal(503, "unavailable", "Try again");
    expect((await harness.folder.push()).ok).toBe(true);
    placed.edges.placing = undefined;
    expect((await second.folder.push()).ok).toBe(true);
    // The witness: the other Mac found no placement, and made one from the title.
    expect([...placed.edges.placements(harness.settings.id).values()]).toEqual([
      "Plan.md",
    ]);
    return placed.edges;
  }

  it("keeps a new note in the directory it was saved in when another Mac placed it before this Mac's placement landed", async () => {
    const edges = await placedMeanwhile("placement-saved-wins");
    const [id] = edges.placements(harness!.settings.id).keys();
    // An edge the server made earlier by its clock than this Mac's own by this Mac's.
    for (const edge of edges.edges.values()) {
      edge.created_at = "2020-01-01T00:00:00.000Z";
    }
    expect((await harness!.folder.device().catchUp()).ok).toBe(true);
    expect((await harness!.folder.pull()).ok).toBe(true);
    expect(
      idIn(harness!, "Work/Plan.md"),
      "a pull moved the file while this Mac's own placement waited",
    ).toBe(id);

    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.drain.gave_way).toBe(0);
    expect((await second!.folder.push()).ok).toBe(true);
    expect((await harness!.folder.push()).ok).toBe(true);
    for (const mac of [harness!, second!]) {
      expect(idIn(mac, "Work/Plan.md")).toBe(id);
      expect(existsSync(join(mac.dir, "Plan.md"))).toBe(false);
    }
    expect(
      [...edges.edges.values()].map((edge) => [
        edge.properties?.path,
        edge.version,
      ]),
      "the two Macs moved the placement more than once",
    ).toEqual([["Work/Plan.md", 2]]);
    const queued = await harness!.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((row) => row.verdict === "refused"),
    ).toEqual([]);
  });

  it("keeps a new note in the directory it was saved in while it cannot read the placement another Mac made first", async () => {
    const edges = await placedMeanwhile("placement-saved-unread");
    const [id] = edges.placements(harness!.settings.id).keys();
    edges.listing = () => refusal(503, "unavailable", "Try again");
    expect((await harness!.folder.push()).ok).toBe(true);
    const refused = await harness!.folder.device().queue();
    expect(
      refused.ok &&
        refused.value
          .filter((row) => row.kind === "create_edge")
          .map((row) => row.verdict),
      "the placement was not refused, or the read after it was answered",
    ).toEqual(["refused"]);
    expect((await harness!.folder.device().catchUp()).ok).toBe(true);
    expect((await harness!.folder.pull()).ok).toBe(true);
    expect(
      idIn(harness!, "Work/Plan.md"),
      "a pull moved the file before this Mac read the server's placement",
    ).toBe(id);

    edges.listing = undefined;
    expect((await harness!.folder.push()).ok).toBe(true);
    expect((await second!.folder.push()).ok).toBe(true);
    for (const mac of [harness!, second!]) {
      expect(idIn(mac, "Work/Plan.md")).toBe(id);
      expect(existsSync(join(mac.dir, "Plan.md"))).toBe(false);
    }
    const queued = await harness!.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((row) => row.verdict === "refused"),
    ).toEqual([]);
  });

  it("follows the directory a person moved a new note to on another Mac before this Mac's placement landed", async () => {
    const edges = await placedMeanwhile("placement-saved-moved");
    const [id] = edges.placements(harness!.settings.id).keys();
    mkdirSync(join(second!.dir, "Chosen"));
    renameSync(
      join(second!.dir, "Plan.md"),
      join(second!.dir, "Chosen", "Plan.md"),
    );
    expect((await second!.folder.push()).ok).toBe(true);
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.drain.gave_way).toBe(1);
    expect((await second!.folder.push()).ok).toBe(true);
    for (const mac of [harness!, second!]) {
      expect(idIn(mac, "Chosen/Plan.md")).toBe(id);
    }
    expect([...edges.edges.values()].map((edge) => edge.version)).toEqual([2]);
  });

  it("follows the placement another Mac made first, and leaves no refusal behind", async () => {
    const id = "01a00000-0000-7000-8000-0000000016g1";
    const placed = await placedHarness("placement-duplicate", [
      { id, title: "Idea" },
    ]);
    harness = placed.harness;
    second = await anotherMac(harness, "placement-duplicate-second");
    for (const mac of [harness, second]) {
      expect((await mac.folder.pull()).ok).toBe(true);
    }
    expect((await harness.folder.push()).ok).toBe(true);
    mkdirSync(join(harness.dir, "Kept"));
    renameSync(
      join(harness.dir, "Idea.md"),
      join(harness.dir, "Kept", "Idea.md"),
    );
    expect((await harness.folder.push()).ok).toBe(true);

    expect((await second.folder.device().catchUp()).ok).toBe(true);
    expect((await second.folder.pull()).ok).toBe(true);
    expect(
      idIn(second, "Kept/Idea.md"),
      "a Mac followed its own waiting placement over the older one another Mac made",
    ).toBe(id);
    // The drain's own read of the edge fails, so it reads nothing to give way; the next drain gives way.
    placed.edges.failListings = 1;
    const listings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${id}/edges`,
      ).length;
    const before = listings();
    const failed = await second.folder.push();
    expect(failed.ok, JSON.stringify(failed)).toBe(true);
    if (!failed.ok) return;
    expect(failed.value.drain.unavailable).toBeTruthy();
    expect(failed.value.drain.gave_way).toBe(0);
    // The witness: this drain is the one the server refused the placement in.
    expect(
      failed.value.drain.verdicts.map((entry) => [entry.kind, entry.verdict]),
    ).toEqual([["create_edge", "refused"]]);
    expect(
      listings() - before,
      "a drain that could not reach the server read again to give way",
    ).toBe(0);
    const late = await second.folder.push();
    expect(late.ok, JSON.stringify(late)).toBe(true);
    if (!late.ok) return;
    // The witness: giving way reads the item's edges.
    expect(listings()).toBeGreaterThan(before);
    // The witness: the server refused the second Mac's placement as one it
    // already holds.
    expect(
      harness.server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/edges" &&
          (JSON.parse(request.body) as { edge_type?: string }).edge_type ===
            "in-folder",
      ).length,
    ).toBe(2);
    const queued = await second.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((row) => row.verdict === "refused"),
      "a placement another Mac made first was left behind as a refusal",
    ).toEqual([]);
    expect(
      idIn(second, "Kept/Idea.md"),
      "the second Mac did not follow the placement the server holds",
    ).toBe(id);
    expect(existsSync(join(second.dir, "Idea.md"))).toBe(false);
    expect(late.value.drain.gave_way).toBe(1);
    const held = await second.folder.device().edgesFrom(id);
    expect(
      held.ok &&
        held.value.filter((edge) => edge.edge_type === "in-folder").length,
      "the copy holds this Mac's refused placement beside the server's",
    ).toBe(1);
  });

  it("sends a placement the server refused once, until the settings or the key change", async () => {
    let keyId = "narrowed-key";
    let refusing = true;
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      refusing && edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-refused", {
      key: [() => answers.currentKey(keyId, { "*": "write" })],
      events: [edges.stream()],
    });
    scriptFolderWrites(harness, { edges });
    for (const name of ["one.md", "two.md"]) {
      put(harness, name, `---\ntitle: ${name}\n---\nwords\n`);
    }
    const placings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/edges" &&
          (JSON.parse(request.body) as { edge_type?: string }).edge_type ===
            "in-folder",
      ).length;
    const push = async (passes: number): Promise<PushReport | undefined> => {
      let last: PushReport | undefined;
      for (let pass = 0; pass < passes; pass += 1) {
        const pushed = await harness!.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        if (pushed.ok) last = pushed.value;
      }
      return last;
    };
    await push(1);
    put(harness, "three.md", "---\ntitle: three.md\n---\nwords\n");
    const refused = await push(4);
    expect(
      placings(),
      "a placement the server refused was sent again pass after pass",
    ).toBe(3);
    expect(refused?.pull?.unplaced).toBe(3);

    renameSync(join(harness.dir, "one.md"), join(harness.dir, "moved.md"));
    await push(3);
    expect(
      placings(),
      "a file moved after its placement was refused was not tried at its new path, or was tried again and again",
    ).toBe(4);

    harness.settings.version += 1;
    harness.settings.settings = {
      ...harness.settings.settings,
      defaults: { tags: ["changed"] },
    };
    edges.logItem(
      "item.updated",
      answers.updated(folderItem(harness.settings)),
    );
    await push(4);
    expect(placings()).toBe(7);

    keyId = "another-key";
    refusing = false;
    await push(2);
    expect(placings()).toBe(10);
    expect(edges.placements(harness.settings.id).size).toBe(3);
  });

  it("keeps a file where the person moved it when the server refuses the move", async () => {
    let refusing = false;
    const edges = new EdgeDoor();
    edges.placing = () =>
      refusing
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-move-refused");
    scriptFolderWrites(harness, { edges });
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = idIn(harness, "one.md") ?? "";
    expect(edges.placements(harness.settings.id).get(id)).toBe("one.md");

    refusing = true;
    renameSync(join(harness.dir, "one.md"), join(harness.dir, "renamed.md"));
    for (let pass = 0; pass < 3; pass += 1) {
      expect((await harness.folder.push()).ok).toBe(true);
    }
    // The witness: the move was sent, and refused.
    expect(
      harness.server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.pathname.startsWith("/edges/"),
      ).length,
    ).toBe(1);
    expect(edges.placements(harness.settings.id).get(id)).toBe("one.md");
    expect(
      idIn(harness, "renamed.md"),
      "a move the server refused took the file back to the path the server holds, undoing the rename",
    ).toBe(id);
    expect(existsSync(join(harness.dir, "one.md"))).toBe(false);
  });

  it("keeps a save made while a move writes the file, in the moved file", async () => {
    const moving = "01a00000-0000-7000-8000-00000000fa71";
    const placed = await placedHarness("placement-last-look", [
      { id: moving, title: "Moving", path: "moving.md" },
    ]);
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    placed.edges.relocate(moving, harness.settings.id, "moved/moving.md");
    const pushed = await withFault("save-before-last-look", () =>
      harness!.folder.push(),
    );
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness: the move was made.
    expect(idIn(harness, "moved/moving.md")).toBe(moving);
    expect(existsSync(join(harness.dir, "moving.md"))).toBe(false);
    expect(
      read(harness, "moved/moving.md"),
      "the move's write went over the file the person saved meanwhile",
    ).toContain("saved meanwhile");
  });

  it("skips a placement the filesystem refuses, and keeps the file where it was", async () => {
    const [blocker, victim, long, moving] = [
      "01a00000-0000-7000-8000-0000000016i1",
      "01a00000-0000-7000-8000-0000000016i2",
      "01a00000-0000-7000-8000-0000000016i3",
      "01a00000-0000-7000-8000-0000000016i4",
    ];
    const placed = await placedHarness("placement-unwritable", [
      { id: blocker, title: "Blocker", path: "Blocker.md" },
      { id: victim, title: "Victim", path: "Victim.md" },
      { id: long, title: "Long", path: "Long.md" },
      { id: moving, title: "Moving", path: "moving.md" },
    ]);
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    const folderId = harness.settings.id;
    placed.edges.relocate(victim, folderId, "Blocker.md/Victim.md");
    placed.edges.relocate(long, folderId, `${"x".repeat(300)}.md`);
    placed.edges.relocate(moving, folderId, "moved/moving.md");
    const pushed = await harness.folder.push();
    expect(
      pushed.ok,
      `a placement the filesystem refused stopped the pull: ${JSON.stringify(pushed)}`,
    ).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.pull?.unwritten).toBe(2);
    expect(
      pushed.value.pull?.flagged
        .filter((file) => file.flag === "unwritten")
        .map((file) => [file.item, file.path]),
      "the pull counted a placement it could not write without naming the item",
    ).toEqual([
      [victim, "Blocker.md/Victim.md"],
      [long, `${"x".repeat(300)}.md`],
    ]);
    expect(
      [idIn(harness, "Victim.md"), idIn(harness, "Long.md")],
      "a file whose new placement could not be written was taken from where it was",
    ).toEqual([victim, long]);
    // The witness: every other file is pulled, a move among them.
    expect(idIn(harness, "moved/moving.md")).toBe(moving);
    expect(existsSync(join(harness.dir, "moving.md"))).toBe(false);
    const again = await harness.folder.push();
    expect(again.ok && again.value.drain.answered).toBe(0);
  });

  it("names a new item's file from its title, cut to the longest name a file system takes", async () => {
    const [first, second, lines, short] = [
      "01a00000-0000-7000-8000-0000000016n1",
      "01a00000-0000-7000-8000-0000000016n2",
      "01a00000-0000-7000-8000-0000000016n3",
      "01a00000-0000-7000-8000-0000000016n4",
    ];
    // 300 bytes of a three-byte character: the two titles differ only past the cut, so their names meet.
    const long = "\u65e5".repeat(100);
    const placed = await placedHarness("placement-long-titles", [
      { id: first, title: long },
      { id: second, title: `${long} again` },
      { id: lines, title: "Line one\nLine two\tend" },
      // The control: a title that fits is its name whole.
      { id: short, title: "Short" },
    ]);
    harness = placed.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      [pulled.value.written, pulled.value.unwritten],
      "a long title's item got no file",
    ).toEqual([4, 0]);
    const cut = `${"\u65e5".repeat(84)}.md`;
    const numbered = `${"\u65e5".repeat(82)} (2).md`;
    expect(Buffer.byteLength(cut)).toBe(255);
    expect(
      [idIn(harness, cut), idIn(harness, numbered)].sort(),
      "two titles cut to one name were not set one beside the other",
    ).toEqual([first, second].sort());
    expect(idIn(harness, "Line one Line two end.md")).toBe(lines);
    expect(idIn(harness, "Short.md")).toBe(short);

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const placements = placed.edges.placements(harness.settings.id);
    expect(
      [first, second, lines, short].map((id) => placements.get(id)).sort(),
    ).toEqual([cut, numbered, "Line one Line two end.md", "Short.md"].sort());
    const before = harness.server.requests.filter(isContentWrite).length;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      harness.server.requests.filter(isContentWrite).length,
      "a cut name kept being placed again",
    ).toBe(before);
  });

  it("reads a placement path with a leading separator from the folder's root", async () => {
    const [rooted, plain] = [
      "01a00000-0000-7000-8000-0000000016p1",
      "01a00000-0000-7000-8000-0000000016p2",
    ];
    const placed = await placedHarness("placement-rooted", [
      { id: rooted, title: "Rooted", path: "/Abs//./Plan.md" },
      { id: plain, title: "Plain", path: "Plain.md" },
    ]);
    harness = placed.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      [pulled.value.outside, pulled.value.written],
      "a rooted placement was refused, or the pull wrote nothing at all",
    ).toEqual([0, 2]);
    expect(idIn(harness, "Abs/Plan.md")).toBe(rooted);
    expect(idIn(harness, "Plain.md")).toBe(plain);
  });

  it("reports each item a pull could not write as one pending download, and as a held file unless its bytes were absent", async () => {
    const bytes = Buffer.from("the bytes this file item names\n");
    const placed = await placedHarness(
      "placement-report",
      [
        {
          id: "01a00000-0000-7000-8000-0000000016r1",
          title: "Control",
          path: "control.md",
        },
        {
          id: "01a00000-0000-7000-8000-0000000016r2",
          title: "Escaping",
          path: "a/../e.md",
        },
        {
          id: "01a00000-0000-7000-8000-0000000016r3",
          title: "Picture",
          path: "picture.png",
        },
        {
          id: "01a00000-0000-7000-8000-0000000016r4",
          type: "core.file",
          title: "broken.txt",
          properties: {
            title: "broken.txt",
            blob_ref: hashOf(bytes),
            mime_type: "text/plain",
          },
        },
      ],
      { query: { types: ["core.note", "core.file"] } },
    );
    harness = placed.harness;
    scriptBlob(harness.server, bytes, Buffer.from("not those bytes\n"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.pull?.flagged.map((file) => [file.path, file.flag]).sort(),
    ).toEqual([
      ["a/../e.md", "outside"],
      ["broken.txt", "absent"],
      ["picture.png", "unsuited"],
    ]);
    const status = `/folders/${harness.settings.id}/status`;
    const report = harness.server.requests
      .filter(
        (request) => request.method === "PUT" && request.pathname === status,
      )
      .map((request) => JSON.parse(request.body) as Record<string, unknown>)
      .at(-1);
    expect(report).toMatchObject({
      pending_downloads: 3,
      problems: [{ code: "held_file", count: 2 }],
    });
  });

  it("reads no other edge to the folder as a placement", async () => {
    const edges = new EdgeDoor();
    let answered = 0;
    edges.placing = (edge) => {
      if (edge.edge_type !== "references") return undefined;
      answered += 1;
      return answered === 1
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : answers.edgeDuplicate(
            {
              from_id: edge.from_id,
              to_id: edge.to_id,
              edge_type: "references",
            },
            edges.head(),
          );
    };
    harness = await folderHarness("placement-other-edges", {
      hydrate: false,
      events: [edges.stream()],
    });
    const folderId = harness.settings.id;
    harness.settings.settings = {
      ...harness.settings.settings,
      defaults: { edges: { references: [folderId] } },
    };
    harness.settings.version = 2;
    expect((await harness.folder.hydrate()).ok).toBe(true);
    scriptFolderWrites(harness, { edges });
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    put(harness, "two.md", "---\ntitle: Two\n---\nwords\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: both default edges were refused.
    expect(answered).toBe(2);
    expect(
      [pushed.value.drain.gave_way, pushed.value.pull?.unplaced],
      "a refusal of another edge to the folder was read as one of its placements",
    ).toEqual([0, 0]);

    const [one, two] = [idIn(harness, "one.md"), idIn(harness, "two.md")];
    edges.relocate(one ?? "", folderId, "moved/one.md");
    edges.relocate(two ?? "", folderId, "moved/two.md");
    const before = harness.server.requests.length;
    const followed = await harness.folder.push();
    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    expect([
      idIn(harness, "moved/one.md"),
      idIn(harness, "moved/two.md"),
    ]).toEqual([one, two]);
    expect(
      harness.server.requests
        .slice(before)
        .filter((request) => request.pathname.startsWith("/edges")),
      "the folder pushed its own placement back over another machine's move",
    ).toEqual([]);
  });

  it("sends a refused placement again once the key's grant is restored, and not while the key cannot be read", async () => {
    let key: Answer = answers.currentKey("fixture-key", { "*": "write" });
    let refusing = false;
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      refusing && edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-grant", { key: [() => key] });
    scriptFolderWrites(harness, { edges });
    const placings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/edges" &&
          (JSON.parse(request.body) as { edge_type?: string }).edge_type ===
            "in-folder",
      ).length;
    const push = async (passes: number) => {
      for (let pass = 0; pass < passes; pass += 1) {
        const pushed = await harness!.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      }
    };
    key = answers.currentKey("fixture-key", { references: "write" });
    refusing = true;
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    await push(3);
    expect(placings()).toBe(1);

    key = refusal(503, "unavailable", "Try again");
    await push(3);
    expect(
      placings(),
      "a key that could not be read was taken for another key",
    ).toBe(1);

    key = answers.currentKey("fixture-key", { "*": "write" });
    refusing = false;
    await push(2);
    expect(
      placings(),
      "a placement refused under a narrowed grant was not sent once the grant was restored",
    ).toBe(2);
    expect(edges.placements(harness.settings.id).size).toBe(1);
  });

  it("keeps a person's journaled delete when another item is placed at its path", async () => {
    const [gone, other] = [
      "01a00000-0000-7000-8000-0000000016k1",
      "01a00000-0000-7000-8000-0000000016k2",
    ];
    const placed = await placedHarness(
      "placement-over-journaled-delete",
      [
        { id: gone, title: "Gone", path: "Gone.md" },
        { id: other, title: "Other", path: "Other.md" },
      ],
      { query: { types: ["core.note"], state: ["active"] } },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    rmSync(join(harness.dir, "Gone.md"));
    const journaled = await harness.folder.scan();
    expect(journaled.ok && journaled.value.missing).toBe(1);
    placed.edges.events.push(
      copyItemEvent(
        String(placed.edges.events.length + 2),
        "item.state_changed",
        wireItem({
          id: gone,
          properties: { title: "Gone", body: "Gone\n" },
          state: "archived",
        }),
      ),
    );
    placed.edges.relocate(other, harness.settings.id, "Gone.md");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness: the other item's file now sits at the path.
    expect(idIn(harness, "Gone.md")).toBe(other);

    await new Promise((resolve) => setTimeout(resolve, 6_000));
    expect((await harness.folder.scan()).ok).toBe(true);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok &&
        queued.value
          .filter((row) => row.kind === "delete_item")
          .map((row) => row.item_id),
      "writing another item at a deleted file's path dropped that file's journaled delete",
    ).toEqual([gone]);
  });

  it("restores another item's binding and journal when a landing fails", async () => {
    const gone = "01a00000-0000-7000-8000-0000000016d8";
    const other = "01a00000-0000-7000-8000-0000000016d9";
    const placed = await placedHarness(
      "failed-placement-over-delete",
      [
        { id: gone, title: "Gone", path: "Gone.md" },
        { id: other, title: "Other", path: "Other.md" },
      ],
      { query: { types: ["core.note"], state: ["active"] } },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    const source = read(harness, "Other.md");
    rmSync(join(harness.dir, "Gone.md"));
    const journaled = await harness.folder.scan();
    expect(journaled.ok && journaled.value.missing).toBe(1);
    placed.edges.events.push(
      copyItemEvent(
        String(placed.edges.events.length + 2),
        "item.state_changed",
        wireItem({
          id: gone,
          properties: { title: "Gone", body: "Gone\n" },
          state: "archived",
        }),
      ),
    );
    placed.edges.relocate(other, harness.settings.id, "Gone.md");
    const dir = harness.dir;
    const away = `${dir}-away`;
    try {
      const failed = await withFault("move-folder-before-write", () =>
        harness!.folder.push(),
      );
      expect(
        failed.ok && failed.value.pull?.unwritten,
        JSON.stringify(failed),
      ).toBe(1);
      expect(existsSync(away)).toBe(true);
    } finally {
      if (existsSync(away)) renameSync(away, dir);
    }
    expect(read(harness, "Other.md")).toBe(source);
    expect(existsSync(join(dir, "Gone.md"))).toBe(false);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Gone.md")?.item_id,
    ).toBe(gone);
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Other.md")?.item_id,
    ).toBe(other);
    await new Promise((resolve) => setTimeout(resolve, 6_000));
    const scanned = await harness.folder.scan();
    expect(scanned.ok && scanned.value.created).toBe(0);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok &&
        queued.value
          .filter((row) => row.kind === "delete_item")
          .map((row) => row.item_id),
    ).toEqual([gone]);
    const retried = await harness.folder.pull();
    expect(retried.ok, JSON.stringify(retried)).toBe(true);
    expect(idIn(harness, "Gone.md")).toBe(other);
  });

  it("follows another Mac's move of an item whose move it was refused", async () => {
    let refusing = false;
    const edges = new EdgeDoor();
    edges.placing = () =>
      refusing
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-refused-then-moved", {
      events: [edges.stream()],
    });
    scriptFolderWrites(harness, { edges });
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = idIn(harness, "one.md") ?? "";
    const moves = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.pathname.startsWith("/edges/"),
      ).length;

    refusing = true;
    renameSync(join(harness.dir, "one.md"), join(harness.dir, "renamed.md"));
    for (let pass = 0; pass < 2; pass += 1) {
      expect((await harness.folder.push()).ok).toBe(true);
    }
    // The witness: the move was refused, and the file kept where it was put.
    expect(moves()).toBe(1);
    expect(idIn(harness, "renamed.md")).toBe(id);

    edges.relocate(id, harness.settings.id, "moved/one.md");
    const followed = await harness.folder.push();
    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    expect(
      existsSync(join(harness.dir, "moved/one.md")),
      "a refusal of this Mac's move kept the file where it sat, so another Mac's later move of the item was never followed",
    ).toBe(true);
    expect(idIn(harness, "moved/one.md")).toBe(id);
    expect(existsSync(join(harness.dir, "renamed.md"))).toBe(false);
    expect(followed.ok && followed.value.pull?.unplaced).toBe(0);
    expect(
      moves(),
      "the folder pushed its own move back over the other Mac's",
    ).toBe(1);
  });

  it("sends a refused move again once a later placement of the item lands", async () => {
    let refusals = 1;
    const edges = new EdgeDoor();
    edges.placing = () => {
      if (refusals === 0) return undefined;
      refusals -= 1;
      return refusal(422, "validation_failed", "Not there");
    };
    harness = await folderHarness("placement-refused-then-landed", {
      events: [edges.stream()],
    });
    scriptFolderWrites(harness, { edges });
    refusals = 0;
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = idIn(harness, "one.md") ?? "";
    const folderId = harness.settings.id;
    const moveTo = async (from: string, to: string) => {
      renameSync(join(harness!.dir, from), join(harness!.dir, to));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    };

    refusals = 1;
    await moveTo("one.md", "there.md");
    // The witness: the move to there.md was refused.
    expect(edges.placements(folderId).get(id)).toBe("one.md");
    await moveTo("there.md", "elsewhere.md");
    expect(edges.placements(folderId).get(id)).toBe("elsewhere.md");

    await moveTo("elsewhere.md", "there.md");
    expect(
      edges.placements(folderId).get(id),
      "a move refused once was never sent again after a later placement of the item landed, so the server placed the file where it no longer sits",
    ).toBe("there.md");
    expect(idIn(harness, "there.md")).toBe(id);
  });

  it("sends a refused placement again while watching, once the key's grant is restored, reading the key at most once a minute", async () => {
    let key: Answer = answers.currentKey("fixture-key", { "*": "write" });
    let refusing = true;
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      refusing && edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    // When the key was last read: the watch reads it again a minute after.
    let keyReadAt = 0;
    harness = await folderHarness("placement-grant-watch", {
      key: [
        () => {
          keyReadAt = Date.now();
          return key;
        },
      ],
    });
    scriptFolderWrites(harness, { edges });
    key = answers.currentKey("fixture-key", { references: "write" });
    const placings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/edges" &&
          (JSON.parse(request.body) as { edge_type?: string }).edge_type ===
            "in-folder",
      ).length;
    const keyReads = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === "/keys/current",
      ).length;
    const afterAdd = keyReads();
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    const watching = harness.folder.watchText();
    let refusedAt = 0;
    try {
      await vi.waitFor(() => expect(placings()).toBe(1), {
        timeout: 20_000,
        interval: 100,
      });
      // The witness: the watch read the key, for the refusal to be recorded
      // under.
      await vi.waitFor(() => expect(keyReads()).toBeGreaterThan(afterAdd), {
        timeout: 20_000,
        interval: 100,
      });
      // Passes enough for a refused placement, or the key, to be asked again at every one, were either.
      const readsAtRefusal = keyReads();
      await new Promise((resolve) => setTimeout(resolve, 5_000));
      expect(placings(), "a refused placement was sent pass after pass").toBe(
        1,
      );
      expect(
        keyReads() - readsAtRefusal,
        "a watch read the key at every pass while a refusal stood, which a server's rate limit does not allow",
      ).toBe(0);

      key = answers.currentKey("fixture-key", { "*": "write" });
      refusing = false;
      refusedAt = keyReadAt;
      await vi.waitFor(
        () => expect(edges.placements(harness!.settings.id).size).toBe(1),
        { timeout: 90_000, interval: 250 },
      );
    } finally {
      await watching.stop();
    }
    // A minute from the read the refusal stands under, and room for the passes after it on a busy machine.
    expect(
      Date.now() - refusedAt,
      "a restored grant was not met within the minute the key is read again in",
    ).toBeLessThan(80_000);
    expect(placings()).toBe(2);
  }, 150_000);

  it("asks a key it could not read again at most once a minute while watching", async () => {
    let key: Answer = answers.currentKey("fixture-key", { "*": "write" });
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-key-unreadable-watch", {
      key: [() => key],
    });
    scriptFolderWrites(harness, { edges });
    key = refusal(503, "unavailable", "Try again");
    const keyReads = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === "/keys/current",
      ).length;
    const afterAdd = keyReads();
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    const watching = harness.folder.watchText();
    try {
      // The witness: the watch asked for the key, and was refused an answer.
      await vi.waitFor(() => expect(keyReads()).toBeGreaterThan(afterAdd), {
        timeout: 20_000,
        interval: 100,
      });
      const first = keyReads();
      await new Promise((resolve) => setTimeout(resolve, 5_000));
      expect(
        keyReads() - first,
        "a watch asked again at every pass for a key it could not read",
      ).toBe(0);
    } finally {
      await watching.stop();
    }
  });

  it("takes a key it could not read when a placement was refused as unchanged, and does not send the placement again", async () => {
    let key: Answer = answers.currentKey("fixture-key", { "*": "write" });
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-key-unread-at-refusal", {
      key: [() => key],
    });
    scriptFolderWrites(harness, { edges });
    const placings = () =>
      harness!.server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/edges" &&
          (JSON.parse(request.body) as { edge_type?: string }).edge_type ===
            "in-folder",
      ).length;
    key = refusal(503, "unavailable", "Try again");
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the placement was sent and refused.
    expect(placings()).toBe(1);

    key = answers.currentKey("fixture-key", { references: "write" });
    for (let pass = 0; pass < 2; pass += 1) {
      expect((await harness.folder.push()).ok).toBe(true);
    }
    expect(
      placings(),
      "a key that could not be read at the refusal was taken for another key once it could, and the placement was refused again",
    ).toBe(1);
  });

  it("says the placements it holds back once while watching", async () => {
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-unplaced-watch");
    scriptFolderWrites(harness, { edges });
    put(harness, "one.md", "---\ntitle: One\n---\nwords\n");
    const unplaced = "placement(s) the server refused";
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(() => expect(watching.stdout).toContain(unplaced), {
        timeout: 20_000,
        interval: 100,
      });
      put(harness, "one.md", read(harness, "one.md") + "more words\n");
      await vi.waitFor(() => expect(sentUpdates(harness!)).toHaveLength(1), {
        timeout: 20_000,
        interval: 100,
      });
      // The witness: the edit's own pass was reported.
      await vi.waitFor(
        () => expect(watching.stdout).toMatch(/0 created, 1 updated/),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      watching.stdout.split(unplaced).length - 1,
      `a watch said the same placements held back at every pass that reported: ${watching.stdout}`,
    ).toBe(1);
  });

  it("gives a contested path to a placed item before an unplaced one, and to a file already there before a new one", async () => {
    const [placedId, fresh] = [
      "01a00000-0000-7000-8000-0000000016j1",
      "01a00000-0000-7000-8000-0000000016j2",
    ];
    const placed = await placedHarness("placement-ranks", [
      { id: placedId, title: "Placed", path: "Shared.md" },
      { id: fresh, title: "Note" },
    ]);
    harness = placed.harness;
    const known = new Set([placedId, fresh]);
    placed.edges.placing = (edge) =>
      edge.edge_type === "in-folder" && !known.has(edge.from_id)
        ? refusal(400, "validation_error", "Not now")
        : undefined;
    put(harness, "Shared.md", "---\ntitle: Mine\n---\nmade here\n");
    put(harness, "Note.md", "---\ntitle: Also mine\n---\nmade here\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const made = (title: string) =>
      String(
        sentCreates(harness!).find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );
    const mine = [made("Mine"), made("Also mine")];
    expect(
      [idIn(harness, "Shared.md"), idIn(harness, "Note.md")],
      "an unplaced item kept a path over a placed one, or a new item took a path over the file already there",
    ).toEqual([placedId, mine[1]]);
    expect([
      idIn(harness, "Shared (2).md"),
      idIn(harness, "Note (2).md"),
    ]).toEqual([mine[0], fresh]);
  });

  it("counts the free number past a file on disk, a path another item is placed at, and its own file", async () => {
    const [first, second_, third] = [
      "01a00000-0000-7000-8000-0000000016k1",
      "01a00000-0000-7000-8000-0000000016k2",
      "01a00000-0000-7000-8000-0000000016k3",
    ];
    const placed = await placedHarness("placement-free", [
      { id: first, title: "First", path: "Shared.md" },
      { id: second_, title: "Second", path: "Shared.md" },
      { id: third, title: "Third", path: "Shared (2).md" },
    ]);
    harness = placed.harness;
    put(harness, "Shared (3).md", "the person's own\n");
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      [
        idIn(harness, "Shared.md"),
        idIn(harness, "Shared (2).md"),
        idIn(harness, "Shared (4).md"),
      ],
      "the free number took a path another item is placed at, or a file on disk",
    ).toEqual([first, third, second_]);
    expect(read(harness, "Shared (3).md")).toBe("the person's own\n");
    expect((await harness.folder.push()).ok).toBe(true);

    placed.edges.relocate(second_, harness.settings.id, "Shared.md");
    expect((await harness.folder.push()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      idIn(harness, "Shared (4).md"),
      "an item left its own file for another number",
    ).toBe(second_);
    expect(existsSync(join(harness.dir, "Shared (5).md"))).toBe(false);
    expect(placed.edges.placements(harness.settings.id).get(second_)).toBe(
      "Shared (4).md",
    );
    const before = harness.server.requests.filter(isContentWrite).length;
    expect((await harness.folder.push()).ok).toBe(true);
    expect(harness.server.requests.filter(isContentWrite).length).toBe(before);
  });

  it("leaves an item unwritten where the folder has no free numbered name beside its path, and writes the others", async () => {
    const [first, second_, other] = [
      "01a00000-0000-7000-8000-0000000016q1",
      "01a00000-0000-7000-8000-0000000016q2",
      "01a00000-0000-7000-8000-0000000016q3",
    ];
    // The ignore list refuses every numbered name, so no number is free.
    const placed = await placedHarness(
      "placement-none-free",
      [
        { id: first, title: "First", path: "Shared.md" },
        { id: second_, title: "Second", path: "Shared.md" },
        { id: other, title: "Other", path: "Other.md" },
      ],
      { ignore: ["* (*).md"] },
    );
    harness = placed.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect([pulled.value.unwritten, pulled.value.beside]).toEqual([1, 0]);
    expect(pulled.value.flagged).toContainEqual({
      path: "Shared.md",
      flag: "unwritten",
      reason: expect.stringContaining("no free numbered name"),
      item: second_,
    });
    expect(idIn(harness, "Shared.md")).toBe(first);
    expect(idIn(harness, "Other.md")).toBe(other);
    expect(
      readdirSync(harness.dir)
        .filter((name) => name.endsWith(".md"))
        .sort(),
    ).toEqual(["Other.md", "Shared.md"]);
    expect(placed.edges.placements(harness.settings.id).get(second_)).toBe(
      "Shared.md",
    );
  });

  it("keeps a written item at its path and leaves the item placed there first unwritten where no numbered name beside it is free", async () => {
    const [claimant, settledId] = [
      "01a00000-0000-7000-8000-0000000016r1",
      "01a00000-0000-7000-8000-0000000016r2",
    ];
    // The claimant's placement is made first, so it ranks ahead once it names the settled item's path.
    const placed = await placedHarness(
      "placement-none-free-settled",
      [
        { id: claimant, title: "Claimant", path: "Claimant.md" },
        { id: settledId, title: "Settled", path: "Shared.md" },
      ],
      { ignore: ["* (*).md"] },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(idIn(harness, "Shared.md")).toBe(settledId);

    placed.edges.relocate(claimant, harness.settings.id, "Shared.md");
    const claimed = await harness.folder.push();
    expect(claimed.ok, JSON.stringify(claimed)).toBe(true);
    if (!claimed.ok) return;
    expect(claimed.value.pull?.unwritten).toBe(1);
    expect(claimed.value.pull?.flagged).toContainEqual({
      path: "Shared.md",
      flag: "unwritten",
      reason: expect.stringContaining("another item's file is at the path"),
      item: claimant,
    });
    expect(idIn(harness, "Shared.md")).toBe(settledId);
    expect(placed.edges.placements(harness.settings.id).get(claimant)).toBe(
      "Shared.md",
    );

    placed.edges.events.push(
      copyItemEvent(
        String(placed.edges.events.length + 2),
        "item.updated",
        wireItem({
          id: settledId,
          version: 2,
          properties: { title: "Settled", body: "changed elsewhere\n" },
        }),
      ),
    );
    const changed = await harness.folder.push();
    expect(changed.ok, JSON.stringify(changed)).toBe(true);
    if (!changed.ok) return;
    expect(
      read(harness, "Shared.md"),
      "the item that kept its path stopped taking changes made elsewhere",
    ).toContain("changed elsewhere\n");
    expect(idIn(harness, "Shared.md")).toBe(settledId);
    expect(changed.value.pull?.unwritten).toBe(1);
  });

  it("numbers the item placed there first at its own numbered name where a written item keeps its path", async () => {
    const [claimant, settledId] = [
      "01a00000-0000-7000-8000-0000000016t1",
      "01a00000-0000-7000-8000-0000000016t2",
    ];
    // Every numbered name but the claimant's own is left out.
    const placed = await placedHarness(
      "placement-none-free-claimant-numbered",
      [
        { id: claimant, title: "Claimant", path: "Shared (2).md" },
        { id: settledId, title: "Settled", path: "Shared.md" },
      ],
      { ignore: ["* (*).md", "!Shared (2).md"] },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(idIn(harness, "Shared (2).md")).toBe(claimant);
    expect(idIn(harness, "Shared.md")).toBe(settledId);

    placed.edges.relocate(claimant, harness.settings.id, "Shared.md");
    const claimed = await harness.folder.push();
    expect(claimed.ok, JSON.stringify(claimed)).toBe(true);
    if (!claimed.ok) return;
    expect([claimed.value.pull?.unwritten, claimed.value.pull?.beside]).toEqual(
      [0, 1],
    );
    expect(idIn(harness, "Shared.md")).toBe(settledId);
    expect(idIn(harness, "Shared (2).md")).toBe(claimant);
    expect(
      readdirSync(harness.dir)
        .filter((name) => name.endsWith(".md"))
        .sort(),
    ).toEqual(["Shared (2).md", "Shared.md"]);
  });

  it("says another item's file is at the path for an item placed at the path of an item left unwritten", async () => {
    const [claimant, settledId, mover] = [
      "01a00000-0000-7000-8000-0000000016u1",
      "01a00000-0000-7000-8000-0000000016u2",
      "01a00000-0000-7000-8000-0000000016u3",
    ];
    const placed = await placedHarness(
      "placement-none-free-chained",
      [
        { id: claimant, title: "Claimant", path: "Claimant.md" },
        { id: settledId, title: "Settled", path: "Shared.md" },
        { id: mover, title: "Mover", path: "Mover.md" },
      ],
      { ignore: ["* (*).md"] },
    );
    harness = placed.harness;
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(idIn(harness, "Claimant.md")).toBe(claimant);

    placed.edges.relocate(claimant, harness.settings.id, "Shared.md");
    placed.edges.relocate(mover, harness.settings.id, "Claimant.md");
    const claimed = await harness.folder.push();
    expect(claimed.ok, JSON.stringify(claimed)).toBe(true);
    if (!claimed.ok) return;
    const flagged = claimed.value.pull?.flagged ?? [];
    expect(flagged).toContainEqual({
      path: "Shared.md",
      flag: "unwritten",
      reason: expect.stringContaining("another item's file is at the path"),
      item: claimant,
    });
    expect(
      flagged.find((flag) => flag.item === mover),
      "the item was told a stray file is at the path",
    ).toEqual({
      path: "Claimant.md",
      flag: "unwritten",
      reason: "another item's file is at the path",
      item: mover,
    });
    expect(idIn(harness, "Claimant.md")).toBe(claimant);
    expect(idIn(harness, "Shared.md")).toBe(settledId);
  });

  // The lower-case path is the same file to a Mac, and two files to a device that keeps case.
  it.each(["Shared.bin", "shared.bin"])(
    "moves a written file item beside its path and writes the item placed there first, where both hold the same bytes (%s)",
    async (claimed) => {
      const bytes = Buffer.from("the same bytes in two items");
      const [written, arriving] = [
        "01a00000-0000-7000-8000-0000000016s1",
        "01a00000-0000-7000-8000-0000000016s2",
      ];
      const file = (id: string) => ({
        id,
        type: "core.file",
        properties: {
          title: "Shared.bin",
          blob_ref: hashOf(bytes),
          mime_type: "application/octet-stream",
        },
      });
      const placed = await placedHarness(
        "placement-same-bytes",
        [{ ...file(written), title: "Shared.bin", path: "Shared.bin" }],
        { query: { types: ["core.file"] } },
      );
      harness = placed.harness;
      scriptBlob(harness.server, bytes);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(readFileSync(join(harness.dir, "Shared.bin"))).toEqual(bytes);

      const edges = placed.edges;
      const next = () => String(edges.events.length + 2);
      edges.events.push(
        copyItemEvent(next(), "item.created", wireItem(file(arriving))),
      );
      // Made before the written item's placement, so it ranks first.
      const edge: WireEdgeOptions = {
        id: randomUUID(),
        from_id: arriving,
        to_id: harness.settings.id,
        edge_type: "in-folder",
        properties: { path: claimed },
        created_at: "2026-01-01T00:00:00.000Z",
      };
      edges.hold(edge);
      edges.events.push(
        edgeEvent(next(), "edge.created", wireEdge(edges.edges.get(edge.id)!)),
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      const status = await harness.folder.status();
      expect(status.ok, JSON.stringify(status)).toBe(true);
      if (!status.ok) return;
      expect(
        status.value.files
          .filter((file) => file.path.endsWith(".bin"))
          .map((file) => [file.path, file.item_id])
          .sort(),
        "a file was bound to another item because the two hold the same bytes",
      ).toEqual([
        ["Shared (2).bin", written],
        [claimed, arriving],
      ]);
      expect(readFileSync(join(harness.dir, "Shared (2).bin"))).toEqual(bytes);
      expect(readFileSync(join(harness.dir, claimed))).toEqual(bytes);
    },
  );

  it("places a new item under the most specific first placement naming its type", async () => {
    const image = Buffer.from("an image the server holds");
    const plain = Buffer.from("a file the server holds");
    harness = await folderHarness("placement-first-specific", {
      settings: {
        query: { types: ["core.file"] },
        first_placement: {
          "core.file": "Files/",
          "core.file.image": "Images/",
        },
      },
      items: {
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000016l1",
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hashOf(image),
                mime_type: "image/png",
              },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000016l2",
              type: "core.file",
              properties: {
                title: "data.bin",
                blob_ref: hashOf(plain),
                mime_type: "application/octet-stream",
              },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    scriptBlob(harness.server, image);
    scriptBlob(harness.server, plain);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      existsSync(join(harness.dir, "Images", "photo.png")),
      "an image went under its parent type's first placement over its own",
    ).toBe(true);
    expect(existsSync(join(harness.dir, "Files", "data.bin"))).toBe(true);
  });

  it("names the permission a key without in-folder write lacks, when it is added", async () => {
    const grants: Array<[Record<string, "read" | "write">, boolean]> = [
      [{ references: "write" }, false],
      [{ "*": "write", "in-folder": "read" }, false],
      [{ "*": "write", "in-folder.*": "read" }, false],
      [{ "in-folder.*": "write" }, true],
      [{ "*": "read", "in-folder.*": "write" }, true],
      [{ "*": "write" }, true],
    ];
    for (const [grant, places] of grants) {
      const server = await ScriptedServer.start();
      scriptHydration(server, {
        head: "1",
        key: [answers.currentKey("k", grant)],
      });
      const row = scriptFolderItem(server, {
        query: { types: ["core.note"] },
      });
      const parent = tempFolder("marfa-folder-no-placement-");
      const dir = join(parent, "notes");
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.url,
        key: KEY,
      });
      try {
        const added = await folder.add(row.id);
        expect(added.ok, JSON.stringify(grant)).toBe(places);
        if (added.ok) {
          // The witness: an add that is not refused makes the directory and
          // its working copy.
          expect(existsSync(join(dir, ".marfa", "core.sqlite"))).toBe(true);
          continue;
        }
        expect(added.refusal.raw).toContain("edge.in-folder:write");
        const left = existsSync(dir)
          ? readdirSync(dir, { recursive: true })
          : null;
        expect(left, "a refused add left the directory it made").toBeNull();

        const existing = join(parent, "existing");
        mkdirSync(join(existing, ".marfa", "core.sqlite.blobs"), {
          recursive: true,
        });
        writeFileSync(join(existing, "Note.md"), "the person's note\n");
        const before = readdirSync(existing, { recursive: true }).sort();
        const again = await new CliFolder(existing, {
          binary: requireBinary(),
          url: server.url,
          key: KEY,
        }).add(row.id);
        expect(again.ok, JSON.stringify(again)).toBe(false);
        if (!again.ok)
          expect(again.refusal.raw).toContain("edge.in-folder:write");
        expect(readdirSync(existing, { recursive: true }).sort()).toEqual(
          before,
        );
        expect(readFileSync(join(existing, "Note.md"), "utf8")).toBe(
          "the person's note\n",
        );
      } finally {
        await server.stop();
      }
    }
  });

  it("does not let placement decide what it holds", async () => {
    const kept = "01a00000-0000-7000-8000-0000000016d1";
    const left = "01a00000-0000-7000-8000-0000000016d2";
    const unplaced = "01a00000-0000-7000-8000-0000000016d3";
    const placed = await placedHarness(
      "placement-not-membership",
      [
        { id: kept, title: "Kept", path: "Kept/one.md", tags: ["keep"] },
        { id: left, title: "Left", path: "Kept/out.md" },
        { id: unplaced, title: "Unplaced", tags: ["keep"] },
      ],
      { query: { types: ["core.note"], filter: 'tags contains "keep"' } },
    );
    harness = placed.harness;
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    // The witness: a placement is followed for an item the query holds.
    expect(idIn(harness, "Kept/one.md")).toBe(kept);
    expect(
      existsSync(join(harness.dir, "Kept", "out.md")) ||
        existsSync(join(harness.dir, "Left.md")),
      "an item the query does not hold got a file because it has a placement here",
    ).toBe(false);
    expect(
      idIn(harness, "Unplaced.md"),
      "an item the query holds got no file because it has no placement here",
    ).toBe(unplaced);
    expect(pulled.value.written).toBe(2);
  });

  describe("a document's name and its title", () => {
    const NOTE = "01a00000-0000-7000-8000-0000000019a1";
    const OTHER = "01a00000-0000-7000-8000-0000000019a2";

    async function notePlaced(
      label: string,
      title = "Plan",
      path = "Plan.md",
    ): Promise<{ edges: EdgeDoor; held: Map<string, DoorItem> }> {
      const placed = await placedHarness(label, [{ id: NOTE, title, path }]);
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(idIn(harness, path)).toBe(NOTE);
      return placed;
    }

    async function retitle(
      mac: FolderHarness,
      title: string,
      id = NOTE,
    ): Promise<void> {
      const item = await mac.folder.device().get(id);
      expect(item.ok, JSON.stringify(item)).toBe(true);
      if (!item.ok) return;
      const queued = await mac.folder
        .device()
        .update(id, { properties: { title }, version: item.value.version });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }

    async function settled(mac: FolderHarness): Promise<void> {
      const files = readdirSync(mac.dir).sort();
      const naming = (request: RecordedRequest): boolean =>
        isContentWrite(request) && !isFormOnly(request);
      const before = mac.server.requests.filter(naming).length;
      const pushed = await mac.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        mac.server.requests.filter(naming).length,
        "the folder went on writing once its name and title agreed",
      ).toBe(before);
      expect(readdirSync(mac.dir).sort()).toEqual(files);
      const once = mac.server.requests.filter(isContentWrite).length;
      const again = await mac.folder.push();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      expect(
        mac.server.requests.filter(isContentWrite).length,
        "the folder sent a placement's form again",
      ).toBe(once);
    }

    function names(mac: FolderHarness): string[] {
      return readdirSync(mac.dir)
        .filter((name) => name.endsWith(".md"))
        .sort();
    }

    function titleOf(held: Map<string, DoorItem>, id = NOTE): unknown {
      return held.get(id)?.properties.title;
    }

    it("sends a renamed note's new name as its title, and rewrites only its title line", async () => {
      const { edges, held } = await notePlaced("title-rename");
      const shown = read(harness!, "Plan.md").replace(
        "title: Plan\n",
        "title: Plan\n# the name it goes by\n",
      );
      expect(shown).toContain("# the name it goes by");
      writeFileSync(join(harness!.dir, "Plan.md"), shown);
      expect((await harness!.folder.push()).ok).toBe(true);
      const before = read(harness!, "Plan.md");
      expect(before).toContain("# the name it goes by");

      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.scan()).ok).toBe(true);
      expect(
        read(harness!, "Roadmap.md"),
        "the rename did not leave the file's title line saying its new name, every other byte as it was",
      ).toBe(before.replace("title: Plan\n", "title: Roadmap\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        titleOf(held),
        "the renamed note kept a title its file no longer has",
      ).toBe("Roadmap");
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      await settled(harness!);
    });

    it("sends a renamed note's new name as its title in a send-only run, which leaves the file's bytes, and a push after it rewrites the title line", async () => {
      const { edges, held } = await notePlaced("title-rename-send-only");
      const before = read(harness!, "Plan.md");
      expect(before).toContain("title: Plan\n");

      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(
        titleOf(held),
        "a send-only run did not send the renamed note's new name as its title",
      ).toBe("Roadmap");
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
      expect(
        read(harness!, "Roadmap.md"),
        "a send-only run wrote into the renamed note's file",
      ).toBe(before);
      expect(names(harness!)).toEqual(["Roadmap.md"]);

      // The witness: the same file, left to a push that pulls, is rewritten.
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        read(harness!, "Roadmap.md"),
        "the push after a send-only run did not bring the title line into step with the name",
      ).toBe(
        before
          .replace("title: Plan\n", "title: Roadmap\n")
          .replace("marfa_version: 1\n", "marfa_version: 2\n"),
      );
      expect(titleOf(held), "the push sent the old title line back").toBe(
        "Roadmap",
      );
      await settled(harness!);
    });

    it("keeps the new name's title where the body is edited after a send-only run that sent it", async () => {
      const { held } = await notePlaced("title-rename-send-only-edit");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");

      appendFileSync(join(harness!.dir, "Roadmap.md"), "a second thought\n");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        titleOf(held),
        "the old title line, still in the file, took the title back",
      ).toBe("Roadmap");
      expect(held.get(NOTE)?.properties.body).toBe("Plan\na second thought\n");
      const text = read(harness!, "Roadmap.md");
      expect(text).toContain("title: Roadmap\n");
      expect(text.endsWith("Plan\na second thought\n")).toBe(true);
      await settled(harness!);
    });

    it("keeps the new name's title through every save made after a send-only run that sent it, before a push writes the title line", async () => {
      const { held } = await notePlaced("title-rename-send-only-saves");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      appendFileSync(join(harness!.dir, "Roadmap.md"), "first\n");
      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(read(harness!, "Roadmap.md")).toContain("title: Plan\n");

      appendFileSync(join(harness!.dir, "Roadmap.md"), "second\n");
      const again = await harness!.folder.pushSendOnly();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      expect(
        titleOf(held),
        "a later save sent the old title line back over the new name's title",
      ).toBe("Roadmap");
      expect(read(harness!, "Roadmap.md")).toContain("title: Plan\n");

      appendFileSync(join(harness!.dir, "Roadmap.md"), "third\n");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(titleOf(held), "a push sent the old title line back").toBe(
        "Roadmap",
      );
      expect(held.get(NOTE)?.properties.body).toBe(
        "Plan\nfirst\nsecond\nthird\n",
      );
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      await settled(harness!);
    });

    it("keeps a title changed elsewhere after a send-only run that sent the new name's, through a body edit", async () => {
      const { held } = await notePlaced("title-rename-send-only-newer");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      appendFileSync(join(harness!.dir, "Roadmap.md"), "first\n");
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");

      await retitle(harness!, "Newer title");
      expect((await harness!.folder.device().drain()).ok).toBe(true);
      expect(titleOf(held)).toBe("Newer title");

      appendFileSync(join(harness!.dir, "Roadmap.md"), "second\n");
      const pushed = await harness!.folder.pushSendOnly();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        titleOf(held),
        "a send-only save set back the title the new name's had replaced",
      ).toBe("Newer title");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(
        titleOf(held),
        "a push set back the title the new name's had replaced",
      ).toBe("Newer title");
    });

    it("keeps a title another Mac set before this copy heard of it, through a body edit in a second send-only run", async () => {
      const { held } = await notePlaced("title-rename-send-only-unheard");
      second = await anotherMac(harness!, "title-rename-send-only-unheard-2");
      expect((await second.folder.pull()).ok).toBe(true);
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");

      await retitle(second, "Newer title");
      expect((await second.folder.device().drain()).ok).toBe(true);
      expect(titleOf(held)).toBe("Newer title");

      appendFileSync(join(harness!.dir, "Roadmap.md"), "second\n");
      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(
        titleOf(held),
        "a body edit made before this copy heard of the newer title set the rename's title back",
      ).toBe("Newer title");
      expect(held.get(NOTE)?.properties.body).toBe("Plan\nsecond\n");
    });

    it("keeps a title changed back to the old one after a send-only run that sent the new name's, through a body edit", async () => {
      const { held } = await notePlaced("title-rename-send-only-back");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");

      await retitle(harness!, "Plan");
      expect((await harness!.folder.device().drain()).ok).toBe(true);
      expect(titleOf(held)).toBe("Plan");
      expect((await harness!.folder.push()).ok).toBe(true);

      appendFileSync(join(harness!.dir, "Roadmap.md"), "second\n");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        titleOf(held),
        "a body edit set back the title the new name's had replaced",
      ).toBe("Plan");
    });

    it("sends a title typed in the line after a send-only run that sent the new name's, and keeps it", async () => {
      const { held } = await notePlaced("title-rename-send-only-typed");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");

      writeFileSync(
        join(harness!.dir, "Roadmap.md"),
        read(harness!, "Roadmap.md").replace(
          "title: Plan\n",
          "title: Later title\n",
        ),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        titleOf(held),
        "a title typed in the line after a send-only run was not kept",
      ).toBe("Later title");
      await settled(harness!);
    });

    it("sends a rename and an edit of the body made in one pass together", async () => {
      const { held } = await notePlaced("title-rename-edit");
      appendFileSync(join(harness!.dir, "Plan.md"), "a second thought\n");
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(held.get(NOTE)?.properties.body).toBe("Plan\na second thought\n");
      const text = read(harness!, "Roadmap.md");
      expect(text).toContain("title: Roadmap\n");
      expect(text.endsWith("Plan\na second thought\n")).toBe(true);
      await settled(harness!);
    });

    it("sends a renamed note's title alone where its file shows no title line", async () => {
      const { held } = await notePlaced("title-rename-unshown");
      writeFileSync(
        join(harness!.dir, "Plan.md"),
        read(harness!, "Plan.md").replace("title: Plan\n", ""),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held), "taking the title line out left the title").toBe(
        undefined,
      );
      expect(read(harness!, "Plan.md")).not.toContain("title:");
      const sent = sentUpdates(harness!).length;

      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentUpdates(harness!)
          .slice(sent)
          .map((update) => update.body.properties),
        "a rename of a file with no title line did not send its new name as the title, alone",
      ).toEqual([{ title: "Roadmap" }]);
      expect(titleOf(held)).toBe("Roadmap");
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      await settled(harness!);
    });

    it("sends no title for a rename to a name the title already makes, and the new name's for any other", async () => {
      const { edges, held } = await notePlaced(
        "title-rename-in-step",
        "Plan: v2",
        "Draft.md",
      );
      renameSync(
        join(harness!.dir, "Draft.md"),
        join(harness!.dir, "Plan- v2.md"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(
        sentUpdates(harness!),
        "a rename to the name the title makes wrote a title no file name can hold over it",
      ).toEqual([]);
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Plan- v2.md",
      );
      renameSync(
        join(harness!.dir, "Plan- v2.md"),
        join(harness!.dir, "plan- V2.md"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(sentUpdates(harness!)).toEqual([]);
      expect(titleOf(held)).toBe("Plan: v2");

      // The witness: a rename to another name sends it.
      renameSync(
        join(harness!.dir, "plan- V2.md"),
        join(harness!.dir, "Other.md"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held)).toBe("Other");
    });

    it("renames a note's file when its title changes in Marfa", async () => {
      const { edges, held } = await notePlaced("title-renames");
      await retitle(harness!, "Roadmap");
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(
        names(harness!),
        "the note's file kept a name its title no longer gives it",
      ).toEqual(["Roadmap.md"]);
      expect(idIn(harness!, "Roadmap.md")).toBe(NOTE);
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
      await settled(harness!);
    });

    it("renames a note's file when its title line is changed in the file", async () => {
      const { edges, held } = await notePlaced("title-line-renames");
      writeFileSync(
        join(harness!.dir, "Plan.md"),
        read(harness!, "Plan.md").replace("title: Plan\n", "title: Roadmap\n"),
      );
      expect((await harness!.folder.scan()).ok).toBe(true);
      expect((await harness!.folder.pull()).ok).toBe(true);
      expect(
        names(harness!),
        "the file took the name of a title the server had not answered",
      ).toEqual(["Plan.md"]);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
      await settled(harness!);
    });

    it("moves a note's file by a rename when its title changes, so an editor holding it follows", async () => {
      await notePlaced("title-renames-in-place");
      const before = statSync(join(harness!.dir, "Plan.md")).ino;
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.device().drain()).ok).toBe(true);
      await expect(
        withFault("crash-before-rename=Roadmap.md", () =>
          harness!.folder.pull(),
        ),
      ).rejects.toThrow(/could not be run/);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(
        statSync(join(harness!.dir, "Roadmap.md")).ino,
        "the file was written anew under its new name, and the old one would be deleted, so an editor holding it loses it",
      ).toBe(before);
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      expect(idIn(harness!, "Roadmap.md")).toBe(NOTE);
      await settled(harness!);
    });

    it("leaves the temporary file a crashed pull left in a send-only run, and removes it in the push after", async () => {
      await notePlaced("title-crash-send-only");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.device().drain()).ok).toBe(true);
      await expect(
        withFault("crash-before-rename=Roadmap.md", () =>
          harness!.folder.pull(),
        ),
      ).rejects.toThrow(/could not be run/);
      const left = () =>
        readdirSync(harness!.dir).filter(
          (name) => name.startsWith(".marfa-") && name.endsWith(".tmp"),
        );
      const crashed = left();
      expect(
        crashed,
        "the crash left no temporary file, so the cases below show nothing",
      ).toHaveLength(1);

      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(
        left(),
        "a send-only run removed a file from the directory",
      ).toEqual(crashed);

      // The witness: a push that writes files removes it.
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(left()).toEqual([]);
    });

    it("moves a file by a rename when another Mac moves its placement", async () => {
      await notePlaced("placement-move-in-place");
      second = await anotherMac(harness!, "placement-move-in-place-second");
      expect((await second.folder.pull()).ok).toBe(true);
      const before = statSync(join(harness!.dir, "Plan.md")).ino;
      mkdirSync(join(second.dir, "Archive"));
      renameSync(
        join(second.dir, "Plan.md"),
        join(second.dir, "Archive", "Plan.md"),
      );
      expect((await second.folder.push()).ok).toBe(true);
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
      expect(
        statSync(join(harness!.dir, "Archive", "Plan.md")).ino,
        "another Mac's move wrote the file anew and deleted the old one, so an editor holding it loses it",
      ).toBe(before);
    });

    it.each([
      ["a crash", "crash-after-move-rename=Plan.md"],
      ["a failed record", "move-record-fails=Plan.md"],
    ])(
      "keeps the item when %s cuts off another Mac's move after the rename",
      async (_how, fault) => {
        const { held } = await notePlaced(`placement-move-cut-${fault}`);
        second = await anotherMac(
          harness!,
          `placement-move-cut-second-${fault}`,
        );
        expect((await second.folder.pull()).ok).toBe(true);
        // A path that sorts after the one it left.
        mkdirSync(join(second.dir, "Projects"));
        renameSync(
          join(second.dir, "Plan.md"),
          join(second.dir, "Projects", "Plan.md"),
        );
        expect((await second.folder.push()).ok).toBe(true);
        const cut = await withFault(fault, () => harness!.folder.push()).catch(
          (error: unknown) => error,
        );
        expect(
          cut instanceof Error || !(cut as { ok: boolean }).ok,
          JSON.stringify(cut),
        ).toBe(true);
        // The witness that the move was cut off after its rename.
        expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
        expect(idIn(harness!, "Projects/Plan.md")).toBe(NOTE);
        for (let pass = 0; pass < 2; pass += 1) {
          await new Promise((resolve) => setTimeout(resolve, 6_000));
          const pushed = await harness!.folder.push();
          expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
          expect(pushed.ok && pushed.value.scan.trashed).toEqual([]);
        }
        expect(
          harness!.server.requests.filter(
            (r) => r.method === "DELETE" && r.pathname === `/items/${NOTE}`,
          ),
          "the path the move left was taken for a deleted file",
        ).toEqual([]);
        expect(held.get(NOTE)?.state).toBeUndefined();
        expect(idIn(harness!, "Projects/Plan.md")).toBe(NOTE);
      },
    );

    it("takes an old buffer saved where another Mac moved the file from as a save of its note, never a new item", async () => {
      const { held } = await notePlaced("placement-move-old-buffer");
      second = await anotherMac(harness!, "placement-move-old-buffer-second");
      expect((await second.folder.pull()).ok).toBe(true);
      const buffer = read(harness!, "Plan.md");
      mkdirSync(join(second.dir, "Archive"));
      renameSync(
        join(second.dir, "Plan.md"),
        join(second.dir, "Archive", "Plan.md"),
      );
      expect((await second.folder.push()).ok).toBe(true);
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "an old buffer of the note saved where its file was became a second note",
      ).toEqual([]);
      expect(held.get(NOTE)?.properties.body).toBe("Plan, saved late\n");
      expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
      expect(read(harness!, "Archive/Plan.md")).toContain("Plan, saved late\n");
      await settled(harness!);
    });

    it("leaves an old buffer saved where another Mac moved the file from where it is in a send-only run, and takes it in the push after", async () => {
      const { held } = await notePlaced("placement-move-old-buffer-send-only");
      second = await anotherMac(
        harness!,
        "placement-move-old-buffer-send-only-second",
      );
      expect((await second.folder.pull()).ok).toBe(true);
      const buffer = read(harness!, "Plan.md");
      mkdirSync(join(second.dir, "Archive"));
      renameSync(
        join(second.dir, "Plan.md"),
        join(second.dir, "Archive", "Plan.md"),
      );
      expect((await second.folder.push()).ok).toBe(true);
      expect((await harness!.folder.push()).ok).toBe(true);
      const moved = read(harness!, "Archive/Plan.md");
      const saved = buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n");
      put(harness!, "Plan.md", saved);

      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(
        read(harness!, "Plan.md"),
        "a send-only run moved the old buffer out of the place it was saved",
      ).toBe(saved);
      expect(
        read(harness!, "Archive/Plan.md"),
        "a send-only run replaced the moved file with the old buffer",
      ).toBe(moved);
      expect(sentCreates(harness!)).toEqual([]);

      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(sentCreates(harness!)).toEqual([]);
      expect(held.get(NOTE)?.properties.body).toBe("Plan, saved late\n");
      expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
      expect(read(harness!, "Archive/Plan.md")).toContain("Plan, saved late\n");
    });

    it("holds an old buffer through a send-only run while the moved file holds an edit of its own, and makes no new item in the push after", async () => {
      const { held } = await notePlaced("title-old-buffer-send-only-edited");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      appendFileSync(join(harness!.dir, "Roadmap.md"), "edited here\n");
      const saved = buffer.replace(/\nPlan\n$/, "\nsaved late\n");
      put(harness!, "Plan.md", saved);

      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(sentCreates(harness!)).toEqual([]);
      expect(read(harness!, "Plan.md")).toBe(saved);

      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        sentCreates(harness!),
        "an old buffer held by a send-only run became a second note in the push after it",
      ).toEqual([]);
      expect(
        pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      ).toEqual([["Plan.md", "waiting"]]);
      expect(read(harness!, "Plan.md")).toBe(saved);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\nedited here\n");
    });

    it("holds an old buffer saved at the old name while the moved file holds an edit of its own, and makes no new item", async () => {
      const { held } = await notePlaced("title-old-buffer-both-edited");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      appendFileSync(join(harness!.dir, "Roadmap.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(sentCreates(harness!)).toEqual([]);
      expect(
        pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      ).toEqual([["Plan.md", "waiting"]]);
      expect(read(harness!, "Plan.md")).toContain("saved late\n");
      expect(held.get(NOTE)?.properties.body).toBe("Plan\nedited here\n");
    });

    it("sends a title typed in the line, then the new name's, when a rename and a line edit come in one pass", async () => {
      const { held } = await notePlaced("title-rename-and-line");
      writeFileSync(
        join(harness!.dir, "Plan.md"),
        read(harness!, "Plan.md").replace("title: Plan\n", "title: Strategy\n"),
      );
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentUpdates(harness!).map(
          (update) => (update.body.properties as Record<string, unknown>).title,
        ),
        "the title the person typed never reached Marfa, so its history lost it",
      ).toEqual(["Strategy", "Roadmap"]);
      expect(titleOf(held)).toBe("Roadmap");
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(read(harness!, "Roadmap.md")).toContain("title: Roadmap\n");
      await settled(harness!);
    });

    it("keeps a note's name and placement when the server refuses its edited title line", async () => {
      const placed = await placedHarness(
        "title-line-refused",
        [{ id: NOTE, title: "Plan", path: "Plan.md" }],
        undefined,
        (door) => {
          const update = door.update.bind(door);
          door.update = ((...args: Parameters<FolderDoor["update"]>) =>
            (args[1].properties as Record<string, unknown> | undefined)
              ?.title === "Strategy"
              ? refusal(422, "validation_failed", "title is reserved")
              : update(...args)) as FolderDoor["update"];
        },
      );
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      writeFileSync(
        join(harness.dir, "Plan.md"),
        read(harness, "Plan.md").replace("title: Plan\n", "title: Strategy\n"),
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.drain.verdicts.map((entry) => entry.verdict),
        "the server did not refuse the title",
      ).toContain("refused");
      expect(titleOf(placed.held)).toBe("Plan");
      expect(
        placed.edges.placements(harness.settings.id).get(NOTE),
        "the placement moved for a title the server refused, so every Mac renames the file away from its title",
      ).toBe("Plan.md");
      expect(names(harness)).toEqual(["Plan.md"]);
      expect((await harness.folder.push()).ok).toBe(true);
      expect(placed.edges.placements(harness.settings.id).get(NOTE)).toBe(
        "Plan.md",
      );
      expect(names(harness)).toEqual(["Plan.md"]);
    });

    it("sends a renamed note's title alone on the version its file last showed", async () => {
      const { held } = await notePlaced("title-rename-alone-version");
      writeFileSync(
        join(harness!.dir, "Plan.md"),
        read(harness!, "Plan.md").replace("title: Plan\n", ""),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(read(harness!, "Plan.md")).toMatch(/^marfa_version: 2$/m);
      second = await anotherMac(harness!, "title-rename-alone-version-second");
      expect((await second.folder.pull()).ok).toBe(true);
      const item = await second.folder.device().get(NOTE);
      expect(item.ok).toBe(true);
      if (!item.ok) return;
      expect(
        (
          await second.folder.device().update(NOTE, {
            properties: { status: "draft" },
            version: item.value.version,
          })
        ).ok,
      ).toBe(true);
      expect((await second.folder.device().drain()).ok).toBe(true);
      expect((await harness!.folder.device().catchUp()).ok).toBe(true);
      const sent = sentUpdates(harness!).length;
      renameSync(
        join(harness!.dir, "Plan.md"),
        join(harness!.dir, "Roadmap.md"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(
        sentUpdates(harness!)
          .slice(sent)
          .map((update) => [update.body.properties, update.body.version]),
        "the title went on a version the file never showed",
      ).toEqual([[{ title: "Roadmap" }, 2]]);
      expect(titleOf(held)).toBe("Roadmap");
      expect(held.get(NOTE)?.properties.status).toBe("draft");
    });

    it("sends only the placement for a rename of a document that is not Markdown", async () => {
      harness = await folderHarness("placement-rename-text");
      const edges = new EdgeDoor();
      const held = scriptFolderWrites(harness, { edges });
      put(harness, "draft.txt", "words\n");
      expect((await harness.folder.push()).ok).toBe(true);
      const [created] = sentCreates(harness);
      const id = String(created?.id);
      expect(held.get(id)?.properties.title).toBe("draft");
      const before = harness.server.requests.length;
      renameSync(
        join(harness.dir, "draft.txt"),
        join(harness.dir, "final.txt"),
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const sent = harness.server.requests.slice(before).filter(isContentWrite);
      expect(
        sent.map((request) => [request.method, request.pathname.split("/")[1]]),
        "a rename of a text file sent something other than its placement",
      ).toEqual([["PATCH", "edges"]]);
      expect(edges.placements(harness.settings.id).get(id)).toBe("final.txt");
      expect(held.get(id)?.properties.title).toBe("draft");
    });

    it("holds an old buffer saved at the old name while the moved file holds a refused edit, and keeps that edit", async () => {
      const { held } = await notePlaced("title-old-buffer-refused");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      const refused = read(harness!, "Roadmap.md").replace(
        "title: Roadmap\n",
        `title: Roadmap\ntags:\n  - ${"a".repeat(129)}\n`,
      );
      writeFileSync(join(harness!.dir, "Roadmap.md"), refused);
      const flagged = await harness!.folder.push();
      expect(flagged.ok, JSON.stringify(flagged)).toBe(true);
      expect(
        flagged.ok && flagged.value.scan.flagged.map((file) => file.path),
        "the edit was not held, so nothing here is the person's to keep",
      ).toEqual(["Roadmap.md"]);
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(sentCreates(harness!)).toEqual([]);
      expect(
        read(harness!, "Roadmap.md"),
        "an old buffer replaced the moved file and its refused edit",
      ).toBe(refused);
      expect(read(harness!, "Plan.md")).toContain("saved late\n");
      expect(
        pushed.value.scan.flagged
          .filter((file) => file.flag === "waiting")
          .map((file) => file.path),
      ).toEqual(["Plan.md"]);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\n");
    });

    it.each([
      ["before", "save-before-last-look", "saved meanwhile"],
      ["after", "save-after-last-look=Roadmap.md", "saved after the last look"],
    ])(
      "keeps a save made to the moved file %s the last look while an old buffer is taken over it",
      async (moment, fault, saved) => {
        await notePlaced(`title-old-buffer-race-${moment}`);
        const buffer = read(harness!, "Plan.md");
        await retitle(harness!, "Roadmap");
        expect((await harness!.folder.push()).ok).toBe(true);
        put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
        const scanned = await withFault(fault, () => harness!.folder.scan());
        expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
        expect(sentCreates(harness!)).toEqual([]);
        expect(
          read(harness!, "Roadmap.md"),
          "a save made to the moved file was replaced by the old buffer",
        ).toContain(saved);
        expect(read(harness!, "Plan.md")).toContain("saved late\n");
        expect(
          readdirSync(harness!.dir).filter((name) =>
            name.startsWith(".marfa-"),
          ),
        ).toEqual([]);
      },
    );

    it("makes an old buffer saved at the old name a new item once the moved file was edited", async () => {
      const { held } = await notePlaced("title-old-buffer-after-edit");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      writeFileSync(
        join(harness!.dir, "Roadmap.md"),
        read(harness!, "Roadmap.md").replace(/\nPlan\n$/, "\nedited here\n"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(held.get(NOTE)?.properties.body).toBe("edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "an old buffer saved after the moved file was edited was merged into the note",
      ).toHaveLength(1);
      expect(held.get(NOTE)?.properties.body).toBe("edited here\n");
      expect(read(harness!, "Roadmap.md")).toContain("edited here\n");
    });

    it("makes a later copy at the old name a new item, and leaves the note as it was", async () => {
      const { held } = await notePlaced("title-old-name-copy");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      for (const body of ["second\n", "third\n"]) {
        const item = await harness!.folder.device().get(NOTE);
        expect(item.ok).toBe(true);
        if (!item.ok) return;
        expect(
          (
            await harness!.folder.device().update(NOTE, {
              properties: { body },
              version: item.value.version,
            })
          ).ok,
        ).toBe(true);
        expect((await harness!.folder.push()).ok).toBe(true);
      }
      expect(read(harness!, "Roadmap.md")).toMatch(/^marfa_version: 4$/m);
      put(
        harness!,
        "Plan.md",
        read(harness!, "Roadmap.md").replace(/\nthird\n$/, "\nmy copy\n"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "a copy made at the old name was merged into the note",
      ).toHaveLength(1);
      expect(held.get(NOTE)?.properties.body).toBe("third\n");
      expect(read(harness!, "Roadmap.md")).toContain("third\n");
      expect(read(harness!, "Plan.md")).toContain("my copy\n");
      expect(idIn(harness!, "Plan.md")).not.toBe(NOTE);
    });

    it("keeps a file at its old path, whole, when the rename that moves it is refused", async () => {
      await notePlaced("placement-move-rename-refused");
      second = await anotherMac(
        harness!,
        "placement-move-rename-refused-second",
      );
      expect((await second.folder.pull()).ok).toBe(true);
      const before = read(harness!, "Plan.md");
      const identity = statSync(join(harness!.dir, "Plan.md")).ino;
      mkdirSync(join(second.dir, "Archive"));
      renameSync(
        join(second.dir, "Plan.md"),
        join(second.dir, "Archive", "Plan.md"),
      );
      expect((await second.folder.push()).ok).toBe(true);
      const refused = await withFault("rename-new-unsupported=Plan.md", () =>
        harness!.folder.push(),
      );
      expect(refused.ok, JSON.stringify(refused)).toBe(true);
      if (!refused.ok) return;
      expect(refused.value.pull?.unwritten).toBe(1);
      expect(read(harness!, "Plan.md")).toBe(before);
      expect(statSync(join(harness!.dir, "Plan.md")).ino).toBe(identity);
      expect(existsSync(join(harness!.dir, "Archive", "Plan.md"))).toBe(false);
      // The witness: without the refusal, the move is made.
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(statSync(join(harness!.dir, "Archive", "Plan.md")).ino).toBe(
        identity,
      );
    });

    it("keeps a save made to the moved file under a numbered name where another file took its path meanwhile", async () => {
      const { held } = await notePlaced("title-old-buffer-kept-beside");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      const scanned = await withFault(
        "write-after-last-look=Roadmap.md,create-before-put-back=Roadmap.md",
        () => harness!.folder.scan(),
      );
      expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      if (!scanned.ok) return;
      expect(
        readdirSync(harness!.dir).filter((name) => name.endsWith(".tmp")),
        "the person's save was left under a name the next process removes",
      ).toEqual([]);
      expect(read(harness!, "Roadmap (2).md")).toContain(
        "written after the last look",
      );
      expect(
        scanned.value.flagged.find((file) => file.path === "Plan.md")?.reason,
      ).toContain("Roadmap (2).md");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(read(harness!, "Roadmap (2).md")).toContain(
        "written after the last look",
      );
      expect(idIn(harness!, "Roadmap (2).md")).toBe(NOTE);
      expect(String(held.get(NOTE)?.properties.body)).toContain(
        "written after the last look",
      );
      const [appeared] = sentCreates(harness!);
      expect(appeared?.id).not.toBe(NOTE);
      expect(idIn(harness!, "Roadmap.md")).toBe(appeared?.id);
    });

    it("holds an old buffer until the person changes that file, whatever the moved file does", async () => {
      const { held } = await notePlaced("title-old-buffer-stays-held");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      appendFileSync(join(harness!.dir, "Roadmap.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      const first = await harness!.folder.push();
      expect(first.ok && first.value.scan.flagged.map((f) => f.flag)).toEqual([
        "waiting",
      ]);
      // The moved file's edit is sent; the old buffer still waits.
      for (let pass = 0; pass < 2; pass += 1) {
        const again = await harness!.folder.push();
        expect(again.ok, JSON.stringify(again)).toBe(true);
        expect(
          sentCreates(harness!),
          "an old buffer that was waiting became a new note while nobody touched it",
        ).toEqual([]);
        expect(
          again.ok &&
            again.value.scan.flagged
              .filter((file) => file.flag === "waiting")
              .map((file) => file.path),
        ).toEqual(["Plan.md"]);
      }
      expect(held.get(NOTE)?.properties.body).toBe("Plan\nedited here\n");
      appendFileSync(join(harness!.dir, "Plan.md"), "and more\n");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(sentCreates(harness!)).toHaveLength(1);
    });

    it("counts nothing missing when it finishes taking an old buffer after a crash", async () => {
      await notePlaced("title-old-buffer-crash");
      const buffer = read(harness!, "Plan.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      await expect(
        withFault("crash-after-withdraw=Roadmap.md", () =>
          harness!.folder.scan(),
        ),
      ).rejects.toThrow(/could not be run/);
      expect(existsSync(join(harness!.dir, "Roadmap.md"))).toBe(false);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.scan.missing,
        "the file the old buffer was put in counted as missing",
      ).toBe(0);
      expect(sentCreates(harness!)).toEqual([]);
      expect(read(harness!, "Roadmap.md")).toContain("saved late\n");
      expect(existsSync(join(harness!.dir, "Plan.md"))).toBe(false);
    });

    async function twoNotesPlaced(
      label: string,
      settings?: FolderSettings,
    ): Promise<{ edges: EdgeDoor; held: Map<string, DoorItem> }> {
      const placed = await placedHarness(
        label,
        [
          { id: NOTE, title: "Plan", path: "Plan.md" },
          { id: OTHER, title: "Notes", path: "Notes.md" },
        ],
        settings,
      );
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(idIn(harness, "Plan.md")).toBe(NOTE);
      expect(idIn(harness, "Notes.md")).toBe(OTHER);
      return placed;
    }

    /** The first note is retitled along `titles`, each followed by a push, and the second takes the name `Plan.md` it left. Returns the first note's buffer from before. */
    async function otherTakesItsPlace(
      mac: FolderHarness,
      titles: string[],
    ): Promise<string> {
      const buffer = read(mac, "Plan.md");
      for (const title of titles) {
        await retitle(mac, title);
        expect((await mac.folder.push()).ok).toBe(true);
      }
      await retitle(mac, "Plan", OTHER);
      expect((await mac.folder.push()).ok).toBe(true);
      expect(idIn(mac, "Plan.md")).toBe(OTHER);
      expect(idIn(mac, `${titles.at(-1)}.md`)).toBe(NOTE);
      return buffer;
    }

    function fileOf(mac: FolderHarness, id: string): string | undefined {
      return names(mac).find((name) => idIn(mac, name) === id);
    }

    async function queuedDeletes(mac: FolderHarness): Promise<unknown[]> {
      const queue = await mac.folder.device().queue();
      expect(queue.ok, JSON.stringify(queue)).toBe(true);
      return queue.ok
        ? queue.value.filter((row) => row.kind === "delete_item")
        : [];
    }

    /** The second note keeps its text, has a file of its own with that text, and was never sent for deletion, not even once the grace for a missing file is over. */
    async function otherKept(
      mac: FolderHarness,
      held: Map<string, DoorItem>,
    ): Promise<string> {
      await pastTheGrace();
      const pushed = await mac.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(
        held.get(OTHER)?.properties.body,
        "an old buffer of another note replaced the note's text",
      ).toBe("Notes\n");
      expect(held.get(OTHER)?.state).toBeUndefined();
      expect(
        mac.server.requests.filter(
          (request) =>
            request.method === "DELETE" &&
            request.pathname === `/items/${OTHER}`,
        ),
        "the note whose file an old buffer was saved over was sent for deletion",
      ).toEqual([]);
      expect(await queuedDeletes(mac)).toEqual([]);
      const file = fileOf(mac, OTHER);
      expect(file, "the note has no file once the old buffer was taken").toBe(
        file ?? "a file",
      );
      expect(read(mac, file!)).toContain("Notes\n");
      return file!;
    }

    it.each([
      ["once", ["Roadmap"], "in place"],
      ["twice", ["Roadmap", "Final"], "in place"],
      ["once", ["Roadmap"], "atomically"],
      ["twice", ["Roadmap", "Final"], "atomically"],
    ] as const)(
      "takes an old buffer of a note moved %s as that note's save when another note took its path, and keeps the other note and its file (%s)",
      async (_times, titles, how) => {
        const { held } = await twoNotesPlaced(
          `title-old-buffer-over-other-${titles.length}-${how}`,
        );
        const buffer = await otherTakesItsPlace(harness!, [...titles]);
        const saved = buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n");
        if (how === "in place") put(harness!, "Plan.md", saved);
        else saveAtomically(harness!, "Plan.md", saved);
        const pushed = await harness!.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        expect(
          sentCreates(harness!),
          "an old buffer of the note became a second note",
        ).toEqual([]);
        expect(held.get(NOTE)?.properties.body).toBe("Plan, saved late\n");
        expect(read(harness!, `${titles.at(-1)}.md`)).toContain(
          "Plan, saved late\n",
        );
        const file = await otherKept(harness!, held);
        expect(file).toBe("Plan.md");
        await settled(harness!);
      },
    );

    it("takes an old buffer that kept growing after the move as that note's save", async () => {
      const { held } = await twoNotesPlaced(
        "title-old-buffer-over-other-grown",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      put(
        harness!,
        "Plan.md",
        buffer.replace(
          /\nPlan\n$/,
          "\nPlan\nand a line typed after the move\n",
        ),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(sentCreates(harness!)).toEqual([]);
      expect(held.get(NOTE)?.properties.body).toBe(
        "Plan\nand a line typed after the move\n",
      );
      await otherKept(harness!, held);
    });

    it("makes a copy of an old buffer whose version line is newer than the note's, and keeps the other note and its file", async () => {
      const { held } = await twoNotesPlaced(
        "title-old-buffer-over-other-newer",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      const newer = buffer
        .replace(/^marfa_version: \d+$/m, "marfa_version: 90")
        .replace(/\nPlan\n$/, "\nPlan, a newer copy\n");
      put(harness!, "Plan.md", newer);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(sentCreates(harness!)).toHaveLength(1);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\n");
      const file = await otherKept(harness!, held);
      expect(file, "the person's copy was moved from its path").not.toBe(
        "Plan.md",
      );
      expect(read(harness!, "Plan.md")).toContain("Plan, a newer copy\n");
    });

    it("holds an old buffer saved over another note's file while the moved note holds an unsent edit, and gives the other note its file again", async () => {
      const { held } = await twoNotesPlaced("title-old-buffer-over-other-held");
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      appendFileSync(join(harness!.dir, "Final.md"), "edited here\n");
      const saved = buffer.replace(/\nPlan\n$/, "\nsaved late\n");
      put(harness!, "Plan.md", saved);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(sentCreates(harness!)).toEqual([]);
      expect(
        pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
      ).toEqual([["Plan.md", "waiting"]]);
      expect(read(harness!, "Plan.md")).toBe(saved);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\nedited here\n");
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
    });

    it("leaves an old buffer saved over another note's file in a send-only run, sends nothing for the other note, and takes it in the push after", async () => {
      const { held } = await twoNotesPlaced(
        "title-old-buffer-over-other-send-only",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      const saved = buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n");
      put(harness!, "Plan.md", saved);
      const earlier = sentUpdates(harness!).length;
      const sent = await harness!.folder.pushSendOnly();
      expect(sent.ok, JSON.stringify(sent)).toBe(true);
      expect(read(harness!, "Plan.md")).toBe(saved);
      expect(
        sentUpdates(harness!)
          .slice(earlier)
          .filter((update) => update.id === OTHER),
        "a send-only run sent the old buffer as an edit of the note whose file it was saved over",
      ).toEqual([]);
      expect(sentCreates(harness!)).toEqual([]);
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(held.get(NOTE)?.properties.body).toBe("Plan, saved late\n");
      await otherKept(harness!, held);
    });

    it("counts nothing missing when it is cut off after taking an old buffer saved over another note's file", async () => {
      const { held } = await twoNotesPlaced(
        "title-old-buffer-over-other-crash",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap"]);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      await expect(
        withFault("crash-after-withdraw=Roadmap.md", () =>
          harness!.folder.scan(),
        ),
      ).rejects.toThrow(/could not be run/);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(sentCreates(harness!)).toEqual([]);
      expect(held.get(NOTE)?.properties.body).toBe("Plan, saved late\n");
      await otherKept(harness!, held);
    });

    it("swaps two notes' names through new files, and makes no copy of either", async () => {
      const { held } = await twoNotesPlaced("title-swap-through-new-files");
      const [plan, notes] = [
        read(harness!, "Plan.md"),
        read(harness!, "Notes.md"),
      ];
      saveAtomically(harness!, "Plan.md", notes);
      saveAtomically(harness!, "Notes.md", plan);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "a swap of two notes' names made copies of them",
      ).toEqual([]);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\n");
      expect(held.get(OTHER)?.properties.body).toBe("Notes\n");
      expect(fileOf(harness!, NOTE)).toBe("Notes.md");
      expect(fileOf(harness!, OTHER)).toBe("Plan.md");
      expect(await queuedDeletes(harness!)).toEqual([]);
    });

    it("trades two notes' texts when a program swaps their files with cp over one in place, and makes no copy of either", async () => {
      const { held } = await twoNotesPlaced("title-swap-with-cp");
      const temporary = join(harness!.dir, "swap.tmp");
      copyFileSync(join(harness!.dir, "Plan.md"), temporary);
      copyFileSync(
        join(harness!.dir, "Notes.md"),
        join(harness!.dir, "Plan.md"),
      );
      renameSync(temporary, join(harness!.dir, "Notes.md"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "a swap made with cp made copies of the notes",
      ).toEqual([]);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(held.get(NOTE)?.properties.body).toBe("Notes\n");
      expect(held.get(OTHER)?.properties.body).toBe("Plan\n");
      expect(fileOf(harness!, NOTE)).toBeDefined();
      expect(fileOf(harness!, OTHER)).toBeDefined();
      expect(names(harness!)).toHaveLength(2);
      expect(await queuedDeletes(harness!)).toEqual([]);
    });

    it("gives the other note its file in the push after a send-only run held an old buffer, and sends nothing for it once the buffer is deleted", async () => {
      const { held } = await twoNotesPlaced(
        "title-old-buffer-send-only-then-deleted",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      appendFileSync(join(harness!.dir, "Final.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      expect((await harness!.folder.pushSendOnly()).ok).toBe(true);
      expect((await harness!.folder.push()).ok).toBe(true);
      rmSync(join(harness!.dir, "Plan.md"));
      expect((await harness!.folder.push()).ok).toBe(true);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
      expect(sentCreates(harness!)).toEqual([]);
    });

    it("makes a copy of an old buffer of a note another client put in the bin, and keeps the other note's text and file", async () => {
      const { edges, held } = await twoNotesPlaced(
        "title-old-buffer-of-a-trashed-note",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap"]);
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.trashed",
          wireItem({
            id: NOTE,
            type: "core.note",
            state: "trashed",
            version: 99,
            trashed_at: "2026-09-19T00:00:00.000Z",
            properties: { title: "Roadmap", body: "Plan\n" },
          }),
        ),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(existsSync(join(harness!.dir, "Roadmap.md"))).toBe(false);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        sentCreates(harness!),
        "an old buffer of a note in the bin was not made a copy",
      ).toHaveLength(1);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
      expect(read(harness!, "Plan.md")).toContain("Plan, saved late\n");
    });

    /** The first note leaves a folder of active notes, as another client archives it, after the second took the name it left. Returns the first note's buffer from before. */
    async function noteThatLeft(
      label: string,
    ): Promise<{ held: Map<string, DoorItem>; buffer: string }> {
      const { edges, held } = await twoNotesPlaced(label, {
        query: { types: ["core.note"], state: ["active"] },
      });
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap"]);
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.updated",
          wireItem({
            id: NOTE,
            type: "core.note",
            state: "archived",
            version: 99,
            properties: { title: "Roadmap", body: "Plan\n" },
          }),
        ),
      );
      held.set(NOTE, { ...held.get(NOTE)!, state: "archived", version: 99 });
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(existsSync(join(harness!.dir, "Roadmap.md"))).toBe(false);
      return { held, buffer };
    }

    function asked(mac: FolderHarness): number {
      return mac.server.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname === "/items/bulk-get",
      ).length;
    }

    it("makes a copy of an old buffer of a note that left the folder, and keeps the other note's text and file", async () => {
      const { held, buffer } = await noteThatLeft(
        "title-old-buffer-of-a-note-that-left",
      );
      const before = asked(harness!);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        asked(harness!),
        "the copy, narrowed to active notes, asked the server about a note named at another note's path",
      ).toBe(before);
      expect(
        sentCreates(harness!),
        "an old buffer of a note that left the folder was not made a copy",
      ).toHaveLength(1);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
      expect(read(harness!, "Plan.md")).toContain("Plan, saved late\n");
      expect(
        sentCreates(harness!),
        "a later scan made another copy of the same old buffer",
      ).toHaveLength(1);
    });

    it("makes a copy of a file naming a note the copy never held, saved over another note's file, and asks the server nothing", async () => {
      const { held } = await twoNotesPlaced("title-unknown-id-over-other", {
        query: { types: ["core.note"], state: ["active"] },
      });
      const before = asked(harness!);
      const stranger = read(harness!, "Notes.md")
        .replace(OTHER, "01a00000-0000-7000-8000-0000000019a9")
        .replace(/\nNotes\n$/, "\nFrom another computer\n");
      expect(stranger).toContain("From another computer");
      put(harness!, "Notes.md", stranger);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        asked(harness!),
        "the copy asked the server about a note named at another note's path",
      ).toBe(before);
      expect(
        sentCreates(harness!),
        "a file naming a note the copy never held was not made a copy",
      ).toHaveLength(1);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Notes.md");
      expect(read(harness!, "Notes.md")).toContain("From another computer\n");
    });

    it("keeps the other note's file through a stop while a copy is made over it", async () => {
      const { held } = await twoNotesPlaced("title-copy-over-other-stopped");
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      put(
        harness!,
        "Plan.md",
        buffer
          .replace(/^marfa_version: \d+$/m, "marfa_version: 90")
          .replace(/\nPlan\n$/, "\nPlan, a newer copy\n"),
      );
      await expect(
        withFault("crash-replaced-note-between-steps=Plan.md", () =>
          harness!.folder.scan(),
        ),
      ).rejects.toThrow(/could not be run/);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(sentCreates(harness!)).toHaveLength(1);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
    });

    it("keeps the other note's file through a stop while an old buffer is held beside it", async () => {
      const { held } = await twoNotesPlaced("title-old-buffer-held-stopped");
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      appendFileSync(join(harness!.dir, "Final.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      await expect(
        withFault("crash-replaced-note-between-steps=Plan.md", () =>
          harness!.folder.scan(),
        ),
      ).rejects.toThrow(/could not be run/);
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(pushed.ok && pushed.value.scan.missing).toBe(0);
      expect(sentCreates(harness!)).toEqual([]);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
    });

    it("gives the other note a numbered file when a second old buffer is held at its path before its file is written", async () => {
      const { held } = await twoNotesPlaced("title-second-old-buffer-held");
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap"]);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      expect((await harness!.folder.scan()).ok).toBe(true);
      expect(fileOf(harness!, OTHER)).toBeUndefined();
      appendFileSync(join(harness!.dir, "Roadmap.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved again\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(sentCreates(harness!)).toEqual([]);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
      expect(read(harness!, "Plan.md")).toContain("saved again\n");
    });

    it("keeps the other note's placement where a held old buffer is at its path and no numbered name beside it is free", async () => {
      const { edges, held } = await twoNotesPlaced(
        "title-old-buffer-none-free",
      );
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap"]);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      expect((await harness!.folder.scan()).ok).toBe(true);
      appendFileSync(join(harness!.dir, "Roadmap.md"), "edited here\n");
      // Directories take every number the note could be given, and a scan reads none of them as a file.
      for (let n = 2; n <= 10_001; n += 1) {
        mkdirSync(join(harness!.dir, `Plan (${String(n)}).md`));
      }
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved again\n"));
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(read(harness!, "Plan.md")).toContain("saved again\n");
      expect(edges.placements(harness!.settings.id).get(OTHER)).toBe("Plan.md");
      expect(sentCreates(harness!)).toEqual([]);
      expect(held.get(OTHER)?.properties.body).toBe("Notes\n");
      expect(held.get(OTHER)?.state).toBeUndefined();
      expect(
        harness!.server.requests.filter(
          (request) =>
            request.method === "DELETE" &&
            request.pathname === `/items/${OTHER}`,
        ),
      ).toEqual([]);
    });

    it("follows, on another Mac, the numbered name a note's file is written again at beside a held old buffer", async () => {
      const { held } = await twoNotesPlaced("title-old-buffer-held-macs");
      second = await anotherMac(harness!, "title-old-buffer-held-macs-second");
      expect((await second.folder.pull()).ok).toBe(true);
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      appendFileSync(join(harness!.dir, "Final.md"), "edited here\n");
      put(harness!, "Plan.md", buffer.replace(/\nPlan\n$/, "\nsaved late\n"));
      expect((await harness!.folder.push()).ok).toBe(true);
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Plan.md");
      const followed = await second.folder.push();
      expect(followed.ok, JSON.stringify(followed)).toBe(true);
      expect(
        fileOf(second, OTHER),
        "the other Mac kept the note's file at the name the held save has",
      ).toBe(file);
      expect(read(second, file)).toContain("Notes\n");
      expect(sentCreates(second)).toEqual([]);
    });

    it("makes a copy of a note's file the person copied over another note's file, and gives the other note its file again", async () => {
      const { held } = await twoNotesPlaced("title-copy-over-other");
      writeFileSync(
        join(harness!.dir, "Notes.md"),
        read(harness!, "Plan.md").replace(/\nPlan\n$/, "\nPlan, copied\n"),
      );
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(sentCreates(harness!)).toHaveLength(1);
      expect(held.get(NOTE)?.properties.body).toBe("Plan\n");
      const file = await otherKept(harness!, held);
      expect(file).not.toBe("Notes.md");
      expect(read(harness!, "Notes.md")).toContain("Plan, copied\n");
    });

    it("follows, on another Mac, an old buffer taken over another note's file, and loses neither note", async () => {
      const { held } = await twoNotesPlaced("title-old-buffer-over-other-macs");
      second = await anotherMac(
        harness!,
        "title-old-buffer-over-other-macs-second",
      );
      expect((await second.folder.pull()).ok).toBe(true);
      const buffer = await otherTakesItsPlace(harness!, ["Roadmap", "Final"]);
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved late\n"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      await otherKept(harness!, held);
      const followed = await second.folder.push();
      expect(followed.ok, JSON.stringify(followed)).toBe(true);
      expect(read(second, "Final.md")).toContain("Plan, saved late\n");
      expect(fileOf(second, OTHER), "the other Mac lost the note's file").toBe(
        "Plan.md",
      );
      expect(read(second, "Plan.md")).toContain("Notes\n");
      expect(
        (await second.folder.device().queue()).ok &&
          (await queuedDeletes(second)),
      ).toEqual([]);
      expect(sentCreates(second)).toEqual([]);
    });

    it("takes an old buffer only at the latest eight paths its note was moved from", async () => {
      const { held } = await notePlaced("title-old-buffer-eight-paths");
      const buffer = read(harness!, "Plan.md");
      const titles = [1, 2, 3, 4, 5, 6, 7, 8, 9].map(
        (n) => `Name ${String(n)}`,
      );
      for (const title of titles) {
        await retitle(harness!, title);
        expect((await harness!.folder.push()).ok).toBe(true);
      }
      expect(names(harness!)).toEqual(["Name 9.md"]);
      put(
        harness!,
        "Name 1.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved at the oldest path kept\n"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(
        sentCreates(harness!),
        "an old buffer at one of the latest eight paths became a second note",
      ).toEqual([]);
      expect(held.get(NOTE)?.properties.body).toBe(
        "Plan, saved at the oldest path kept\n",
      );
      // The witness: the path before those is no longer one an old buffer is taken at.
      put(
        harness!,
        "Plan.md",
        buffer.replace(/\nPlan\n$/, "\nPlan, saved past the eight\n"),
      );
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(sentCreates(harness!)).toHaveLength(1);
      expect(held.get(NOTE)?.properties.body).toBe(
        "Plan, saved at the oldest path kept\n",
      );
    });

    it("keeps the placement at the old name when the rename for a new title is refused", async () => {
      const { edges } = await notePlaced("title-rename-refused");
      await retitle(harness!, "Roadmap");
      const pushed = await withFault("rename-new-unsupported=Roadmap.md", () =>
        harness!.folder.push(),
      );
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(names(harness!)).toEqual(["Plan.md"]);
      expect((await harness!.folder.device().drain()).ok).toBe(true);
      expect(
        edges.placements(harness!.settings.id).get(NOTE),
        "the placement moved to a name the file could not take",
      ).toBe("Plan.md");
      // The witness: without the refusal, the rename and placement follow.
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
    });

    it("asks a volume that refused the rename for a new title once, not at every pass of a watch", async () => {
      const { edges } = await notePlaced("title-rename-refused-watch");
      await retitle(harness!, "Roadmap");
      const toNewName = () =>
        harness!.server.requests.filter(
          (request) =>
            request.method === "PATCH" &&
            request.pathname.startsWith("/edges/") &&
            request.body.includes("Roadmap.md"),
        ).length;
      const watching = await withFault(
        "rename-new-unsupported=Roadmap.md",
        async () => harness!.folder.watchText(),
      );
      try {
        // The witness: the watch tried the rename, and put the placement back.
        await vi.waitFor(() => expect(toNewName()).toBeGreaterThan(0), {
          timeout: 20_000,
          interval: 100,
        });
        await new Promise((resolve) => setTimeout(resolve, 5_000));
        expect(
          toNewName(),
          "a watch tried a rename the volume refuses at every pass, moving the placement and back each time",
        ).toBe(1);
      } finally {
        await watching.stop();
      }
      expect(names(harness!)).toEqual(["Plan.md"]);
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe("Plan.md");
    });

    it("keeps the name of a note whose name was not its title", async () => {
      const { held } = await notePlaced("title-drifted", "Plan", "Notes.md");
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(
        names(harness!),
        "a retitle renamed a file whose name was not its title",
      ).toEqual(["Notes.md"]);
      expect(read(harness!, "Notes.md")).toContain("title: Roadmap\n");
      await settled(harness!);
    });

    it("numbers the name a new title makes where another file has it", async () => {
      const other = "01a00000-0000-7000-8000-0000000019a2";
      const placed = await placedHarness("title-rename-numbered", [
        { id: NOTE, title: "Plan", path: "Plan.md" },
        { id: other, title: "Roadmap", path: "Roadmap.md" },
      ]);
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      await retitle(harness, "Roadmap");
      expect((await harness.folder.push()).ok).toBe(true);
      expect(names(harness)).toEqual(["Roadmap (2).md", "Roadmap.md"]);
      expect(idIn(harness, "Roadmap (2).md")).toBe(NOTE);
      expect(idIn(harness, "Roadmap.md")).toBe(other);
      expect(placed.edges.placements(harness.settings.id).get(NOTE)).toBe(
        "Roadmap (2).md",
      );
      expect(placed.edges.placements(harness.settings.id).get(other)).toBe(
        "Roadmap.md",
      );
      await settled(harness);
    });

    it("keeps the name of a note whose new title makes a taken name where no numbered name beside it is free", async () => {
      const other = "01a00000-0000-7000-8000-0000000019a3";
      const placed = await placedHarness("title-rename-none-free", [
        { id: NOTE, title: "Plan", path: "Plan.md" },
        { id: other, title: "Roadmap", path: "Roadmap.md" },
      ]);
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      // Directories take every number the new name could be given, and a pull reads none of them as a file.
      for (let n = 2; n <= 10_001; n += 1) {
        mkdirSync(join(harness.dir, `Roadmap (${String(n)}).md`));
      }
      await retitle(harness, "Roadmap");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(titleOf(placed.held)).toBe("Roadmap");
      // The witness that a taken name is numbered is `numbers the name a new title makes where another file has it`.
      expect(
        readdirSync(harness.dir)
          .filter(
            (name) =>
              name.endsWith(".md") &&
              statSync(join(harness!.dir, name)).isFile(),
          )
          .sort(),
      ).toEqual(["Plan.md", "Roadmap.md"]);
      expect(idIn(harness, "Plan.md")).toBe(NOTE);
      expect(read(harness, "Plan.md")).toContain("title: Roadmap\n");
      expect(idIn(harness, "Roadmap.md")).toBe(other);
      expect(placed.edges.placements(harness.settings.id).get(NOTE)).toBe(
        "Plan.md",
      );
    });

    it("keeps the name of a note whose new title names a path the folder leaves out", async () => {
      const placed = await placedHarness(
        "title-rename-outside",
        [{ id: NOTE, title: "Plan", path: "Plan.md" }],
        { ignore: ["Private*"] },
      );
      harness = placed.harness;
      expect((await harness.folder.pull()).ok).toBe(true);
      await retitle(harness, "Private notes");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(titleOf(placed.held)).toBe("Private notes");
      // The witness that a retitle renames is `renames a note's file when its
      // title changes in Marfa`; here the name stays, and the file is kept
      // current under it rather than left unwritten.
      expect(names(harness)).toEqual(["Plan.md"]);
      expect(read(harness, "Plan.md")).toContain("title: Private notes\n");
      expect(pushed.value.pull?.outside).toBe(0);
      await settled(harness);
    });

    it("counts a name in another case, Unicode form or cleaned spelling as the title's", async () => {
      const decomposed = "Café.md";
      await notePlaced("title-forms", "Café", decomposed);
      expect(names(harness!)).toEqual([decomposed]);
      await settled(harness!);
      for (const title of ["Café", "CAFÉ"]) {
        await retitle(harness!, title);
        expect((await harness!.folder.push()).ok).toBe(true);
        expect(
          names(harness!),
          `a retitle to ${title} renamed the file`,
        ).toEqual([decomposed]);
        await settled(harness!);
      }
      // The witness: a title that makes another name renames the file.
      await retitle(harness!, "Plan: v2");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Plan- v2.md"]);
      await retitle(harness!, "Plan/ v2");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Plan- v2.md"]);
      await settled(harness!);
    });

    it("keeps the name of a file it holds for a refused change, and renames it once the change is taken", async () => {
      const { held } = await notePlaced("title-held");
      const text = read(harness!, "Plan.md");
      writeFileSync(
        join(harness!.dir, "Plan.md"),
        text.replace(
          "title: Plan\n",
          `title: Plan\ntags:\n  - ${"a".repeat(129)}\n`,
        ),
      );
      const flagged = await harness!.folder.push();
      expect(flagged.ok, JSON.stringify(flagged)).toBe(true);
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(
        names(harness!),
        "a file held for a change the folder did not send was renamed",
      ).toEqual(["Plan.md"]);

      writeFileSync(join(harness!.dir, "Plan.md"), text);
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held)).toBe("Roadmap");
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      await settled(harness!);
    });

    it("keeps the name when the title is made blank, and takes the next title's", async () => {
      const { held } = await notePlaced("title-blank");
      await retitle(harness!, "");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(titleOf(held)).toBe("");
      expect(names(harness!), "a blank title renamed the file").toEqual([
        "Plan.md",
      ]);
      await settled(harness!);
      await retitle(harness!, "Roadmap");
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      await settled(harness!);
    });

    it.each([false, true])(
      "keeps a person's rename over a title changed in Marfa before it synced, heard of first: %s",
      async (heard) => {
        const { edges, held } = await notePlaced(`title-both-${String(heard)}`);
        second = await anotherMac(
          harness!,
          `title-both-${String(heard)}-second`,
        );
        expect((await second.folder.pull()).ok).toBe(true);
        await retitle(second, "Roadmap");
        expect((await second.folder.device().drain()).ok).toBe(true);
        expect(titleOf(held)).toBe("Roadmap");
        if (heard) {
          expect((await harness!.folder.device().catchUp()).ok).toBe(true);
        }
        renameSync(
          join(harness!.dir, "Plan.md"),
          join(harness!.dir, "Draft.md"),
        );
        const pushed = await harness!.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        expect(
          titleOf(held),
          "the title changed in Marfa won over the person's later rename",
        ).toBe("Draft");
        expect(
          sentUpdates(harness!)
            .filter((update) => update.body.properties !== undefined)
            .map((update) => [
              (update.body.properties as Record<string, unknown>).title,
              update.body.version,
            ]),
          "the rename's title went on a version other than the one its file showed",
        ).toEqual([
          ["Roadmap", 1],
          ["Draft", 1],
        ]);
        expect(names(harness!)).toEqual(["Draft.md"]);
        expect(read(harness!, "Draft.md")).toContain("title: Draft\n");
        expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
          "Draft.md",
        );
        expect((await second.folder.push()).ok).toBe(true);
        expect(names(second)).toEqual(["Draft.md"]);
        await settled(harness!);
        await settled(second);
      },
    );

    it("settles two Macs that rename one note's file for one new title", async () => {
      const { edges, held } = await notePlaced("title-two-macs");
      second = await anotherMac(harness!, "title-two-macs-second");
      expect((await second.folder.pull()).ok).toBe(true);
      await retitle(second, "Roadmap");
      expect((await second.folder.device().drain()).ok).toBe(true);
      const pulled = await second.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(names(second)).toEqual(["Roadmap.md"]);
      const first = await harness!.folder.push();
      expect(first.ok, JSON.stringify(first)).toBe(true);
      expect(names(harness!)).toEqual(["Roadmap.md"]);
      expect(titleOf(held)).toBe("Roadmap");
      const late = await second.folder.push();
      expect(late.ok, JSON.stringify(late)).toBe(true);
      if (!late.ok) return;
      expect(
        late.value.drain.gave_way,
        "the second Mac's placement went unanswered as stale, or was not sent",
      ).toBe(1);
      for (const mac of [harness!, second]) {
        expect(names(mac)).toEqual(["Roadmap.md"]);
        expect(idIn(mac, "Roadmap.md")).toBe(NOTE);
      }
      expect(edges.placements(harness!.settings.id).get(NOTE)).toBe(
        "Roadmap.md",
      );
      const queued = await second.folder.device().queue();
      expect(
        queued.ok && queued.value.filter((row) => row.verdict === "blocked"),
      ).toEqual([]);
      await settled(harness!);
      await settled(second);
    });
  });
});

describe("writing", () => {
  it("does not read its own writes back as changes", async () => {
    const id = "01a00000-0000-7000-8000-00000000000a";
    const edges = new EdgeDoor();
    const stream = new StreamFeed();
    harness = await folderHarness("folder-echo", {
      events: [edges.held(stream)],
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: { title: "Written", body: "by the folder\n" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });

    const pulled = await harness.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.written).toBe(1);

    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      [scanned.value.created, scanned.value.updated],
      "the folder read its own write back as a change, so every pull queues a push and the two never settle",
    ).toEqual([0, 0]);
    expect(
      scanned.value.unchanged,
      "the file the folder wrote was not recognized at all, so the absence above is the scan seeing nothing rather than seeing its own work",
    ).toBe(1);

    // The control: a change somebody else made is not suppressed.
    writeFileSync(
      join(harness.dir, "Written.md"),
      `${read(harness, "Written.md")}\nedited by a person\n`,
    );
    const edited = await harness.folder.scan();
    expect(edited.ok).toBe(true);
    if (!edited.ok) return;
    expect(
      edited.value.updated,
      "a change the folder did not make was suppressed too, so echo suppression is suppressing everything",
    ).toBe(1);
    expect((await harness.folder.push()).ok).toBe(true);
    const before = sentUpdates(harness).length;
    expect(before).toBe(1);
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      edges.logItem(
        "item.updated",
        door!.update(id, {
          version: rows.get(id)!.version,
          properties: { body: "changed remotely while watching\n" },
        }),
      );
      // The watch reconnects and replays the change.
      stream.end();
      await vi.waitFor(
        () =>
          expect(read(harness!, "Written.md")).toContain(
            "changed remotely while watching",
          ),
        { timeout: 30_000, interval: 100 },
      );
      put(harness, "probe.md", "---\ntitle: Probe\n---\nwatch scan witness\n");
      await vi.waitFor(() => expect(sentTitles(harness!)).toContain("Probe"), {
        timeout: 30_000,
        interval: 100,
      });
      await vi.waitFor(() => expect(watching.stdout).toContain("1 created"), {
        timeout: 30_000,
        interval: 100,
      });
      expect(watching.running(), watching.stderr).toBe(true);
      expect(sentTitles(harness)).toEqual(["Probe"]);
      expect(sentUpdates(harness)).toHaveLength(before);
      put(
        harness,
        "Written.md",
        read(harness, "Written.md").replace(
          "changed remotely while watching",
          "edited locally while watching",
        ),
      );
      await vi.waitFor(
        () =>
          expect(rows.get(id)?.properties.body).toBe(
            "edited locally while watching\n",
          ),
        { timeout: 30_000, interval: 100 },
      );
      expect(sentUpdates(harness).slice(before)).toEqual([
        expect.objectContaining({
          id,
          body: expect.objectContaining({
            properties: expect.objectContaining({
              body: "edited locally while watching\n",
            }),
          }),
        }),
      ]);
    } finally {
      await watching.stop();
    }
  });

  it("sends a file edited twice before a push as two edits, not a conflict with itself", async () => {
    const id = "01a00000-0000-7000-8000-00000000000a";
    harness = await folderHarness("folder-edit-twice", {
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: { title: "Twice", body: "as read\n" },
            },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);

    for (const body of ["first edit", "second edit"]) {
      writeFileSync(
        join(harness.dir, "Twice.md"),
        `---\ntitle: Twice\n---\n${body}\n`,
      );
      const scanned = await harness.folder.scan();
      expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      if (!scanned.ok) return;
      expect(scanned.value.updated).toBe(1);
    }
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;

    expect(
      pushed.value.drain.verdicts
        .filter((entry) => entry.kind === "update_item")
        .map((entry) => entry.verdict),
      "the second edit of the file was not taken as sent: the server merged it against the folder's own first edit as though another machine had written it, and kept the first on the item with the second set aside in a copy",
    ).toEqual(["accepted", "accepted"]);
    expect(
      harness.server.requests
        .filter(
          (request) =>
            request.method === "PATCH" && request.pathname === `/items/${id}`,
        )
        .map(
          (request) =>
            (JSON.parse(request.body) as { version?: unknown }).version,
        ),
    ).toEqual([1, 2]);
    expect(String(rows.get(id)?.properties.body)).toContain("second edit");
  });

  it("sends a file saved twice as two edits where another machine retitled the note meanwhile", async () => {
    const noteId = "01a00000-0000-7000-8000-0000000000a1";
    const controlId = "01a00000-0000-7000-8000-0000000000a2";
    harness = await folderHarness("folder-save-twice-retitled", {
      items: {
        "core.note": [
          {
            item: {
              id: noteId,
              properties: { title: "Note", body: "as read\n" },
            },
          },
          {
            item: {
              id: controlId,
              properties: { title: "Control", body: "as read\n" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    for (const body of ["first save", "second save"]) {
      put(harness, "Note.md", `---\ntitle: Note\n---\n${body}\n`);
      put(harness, "Control.md", `---\ntitle: Control\n---\n${body}\n`);
      const scanned = await harness.folder.scan();
      expect(scanned.ok && scanned.value.updated).toBe(2);
    }
    door?.update(noteId, { properties: { title: "Retitled" }, version: 1 });
    door?.update(controlId, { properties: { notes: "theirs" }, version: 1 });
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;

    const verdicts = (itemId: string) =>
      itemVerdicts(pushed.value.drain.verdicts)
        .filter((entry) => entry.item_id === itemId)
        .map((entry) => entry.verdict);
    // The control: what the other machine changed is nothing the file
    // carries, so both saves land.
    expect(verdicts(controlId)).toEqual(["accepted", "accepted"]);
    expect(
      verdicts(noteId),
      "the second save came back conflicted with the folder's own first, because the title the file carries unchanged was checked against the other machine's",
    ).toEqual(["accepted", "accepted"]);
    expect(rows.get(noteId)?.properties).toEqual({
      title: "Retitled",
      body: "second save\n",
    });
    expect(rows.get(controlId)?.properties).toEqual({
      title: "Control",
      body: "second save\n",
      notes: "theirs",
    });
    expect(read(harness, "Retitled.md")).toContain("second save");
    expect(read(harness, "Retitled.md")).toContain("title: Retitled");
    expect(existsSync(join(harness.dir, "Note.md"))).toBe(false);
    const copiesIn = (held: Iterable<DoorItem>) =>
      [...held].filter((row) => (row.tags ?? []).includes(CONFLICTED_COPY_TAG));
    // The witness: the same two saves, each sent on the version the file
    // was read at, leave a conflicted copy on this door, tagged.
    const control = new FolderDoor([
      [
        noteId,
        {
          properties: { title: "Note", body: "as read\n" },
          source_id: null,
          type: "core.note",
          version: 1,
        },
      ],
    ]);
    control.update(noteId, { properties: { title: "Retitled" }, version: 1 });
    for (const body of ["first save", "second save"]) {
      control.update(
        noteId,
        { properties: { title: "Note", body: `${body}\n` }, version: 1 },
        { resolve: true },
      );
    }
    expect(copiesIn(control.rows.values())).toHaveLength(1);
    expect(
      copiesIn(rows.values()),
      "a save was set aside in a conflicted copy",
    ).toEqual([]);
  });

  it("keeps a file whose newest save conflicted with its own earlier one, and sends it again", async () => {
    const id = "01a00000-0000-7000-8000-0000000000a3";
    harness = await folderHarness("folder-save-against-its-own", {
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: { title: "Note", body: "as read\n" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    put(harness, "Note.md", "---\ntitle: Note\n---\nfirst save\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    put(harness, "Note.md", "---\ntitle: Mine\n---\nsecond save\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    door?.update(id, { properties: { title: "Retitled" }, version: 1 });
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the second save was set aside in a copy, and the item
    // kept the first save's body.
    expect(
      itemVerdicts(pushed.value.drain.verdicts)
        .filter((entry) => entry.item_id === id)
        .map((entry) => entry.verdict),
    ).toEqual(["accepted", "conflicted"]);
    expect(rows.get(id)?.properties.body).toBe("first save\n");
    expect(
      read(harness, "Note.md"),
      "the pull wrote the item's older save over the file holding the newest one",
    ).toContain("second save");

    const again = await harness.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(
      itemVerdicts(again.value.drain.verdicts)
        .filter((entry) => entry.item_id === id)
        .map((entry) => entry.verdict),
    ).toEqual(["accepted"]);
    expect(rows.get(id)?.properties).toEqual({
      title: "Mine",
      body: "second save\n",
    });
    expect(read(harness, "Mine.md")).toContain("second save");
    expect(existsSync(join(harness.dir, "Note.md"))).toBe(false);
  });

  async function heldWhileRetitled(
    label: string,
    id: string,
    extra: Record<string, unknown> = {},
    title = "NOTE",
  ) {
    harness = await folderHarness(label, {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "Note", body: "as read\n", ...extra },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title, body: "as read\n", ...extra },
            }),
          ),
        ]),
      ],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");
    expect(held).toContain("marfa_version: 1");
    door?.update(id, { properties: { title }, version: 1 });
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness that the file was stale: the pull wrote the retitle out,
    // under the name it makes where it is more than a change of case.
    const now = title === "NOTE" ? "Note.md" : `${title}.md`;
    expect(read(harness, now)).toContain(`title: ${title}`);
    expect(read(harness, now)).toContain("marfa_version: 2");
    return { door: door!, rows, held };
  }

  it("takes an old buffer saved at the name a retitle moved its file from as a stale save of its note", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b9";
    const { rows, held } = await heldWhileRetitled(
      "folder-version-base-renamed",
      id,
      {},
      "Retitled",
    );
    expect(existsSync(join(harness!.dir, "Note.md"))).toBe(false);
    // The editor never followed the rename, and saves twice where it read the file.
    for (const body of ["my edit", "my edit, twice"]) {
      put(harness!, "Note.md", held.replace("as read", body));
      const scanned = await harness!.folder.scan();
      expect(scanned.ok && scanned.value.updated, JSON.stringify(scanned)).toBe(
        1,
      );
    }
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentCreates(harness!),
      "an old buffer saved where the note's file was became a second note",
    ).toEqual([]);
    expect(sentUpdates(harness!).map((update) => update.body.version)).toEqual([
      1, 3,
    ]);
    expect(rows.get(id)?.properties).toEqual({
      title: "Retitled",
      body: "my edit, twice\n",
    });
    expect(existsSync(join(harness!.dir, "Note.md"))).toBe(false);
    const now = read(harness!, "Retitled.md");
    expect(now).toContain("title: Retitled");
    expect(now).toContain("my edit, twice");
    expect(now).toContain("marfa_version: 4");
  });

  it("keeps a file held for its name where a retitle moved its note's file from, on a file system that keeps case apart", async () => {
    const id = "01a00000-0000-7000-8000-0000000002a2";
    harness = await folderHarness("folder-moved-save-case", {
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
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "Retitled", body: "as read\n" },
            }),
          ),
        ]),
      ],
    });
    await onCaseSensitiveVolume(harness);
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");
    put(harness, "note.md", held.replace("as read", "a copy"));
    expect(statSync(join(harness.dir, "note.md")).ino).not.toBe(
      statSync(join(harness.dir, "Note.md")).ino,
    );
    const scanned = await harness.folder.scan();
    expect(
      scanned.ok && scanned.value.flagged.map((f) => [f.path, f.flag]),
    ).toEqual([["note.md", "name"]]);
    door?.update(id, { properties: { title: "Retitled" }, version: 1 });
    expect((await harness.folder.push()).ok).toBe(true);
    expect(existsSync(join(harness.dir, "Note.md"))).toBe(false);
    expect(read(harness, "Retitled.md")).toContain("marfa_version: 2");

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      rows.get(id)?.properties,
      "the held file took the place of the note's file",
    ).toEqual({ title: "Retitled", body: "as read\n" });
    expect(read(harness, "note.md")).toContain("a copy");
    expect(read(harness, "Retitled.md")).toContain("as read");

    // The witness: an old buffer at the very name the file left is taken.
    rmSync(join(harness.dir, "note.md"));
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "Note.md", held.replace("as read", "my edit"));
    const taken = await harness.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(rows.get(id)?.properties).toEqual({
      title: "Retitled",
      body: "my edit\n",
    });
    expect(existsSync(join(harness.dir, "Note.md"))).toBe(false);
    expect(read(harness, "Retitled.md")).toContain("my edit");
  });

  it("bases a stale file's edit on the version written in it", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b1";
    const { rows, held } = await heldWhileRetitled("folder-version-base", id);
    // Saved twice before anything is sent: the second is made against the first, not the version the line names.
    for (const body of ["my edit", "my edit, twice"]) {
      put(harness!, "Note.md", held.replace("as read", body));
      const scanned = await harness!.folder.scan();
      expect(scanned.ok && scanned.value.updated).toBe(1);
    }
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;

    expect(
      sentUpdates(harness!).map((update) => update.body.version),
      "an edit went on a version it was not made against: the first on the version the copy holds puts the title it read over the other machine's, and the second on the line the first went on is merged against the first",
    ).toEqual([1, 3]);
    const [first, second] = sentUpdates(harness!).map(
      (update) => update.body.fingerprint,
    );
    expect(
      [typeof first, typeof second, first === second],
      "an edit named its base by version alone, or both named one generation",
    ).toEqual(["string", "string", false]);
    expect(
      pushed.value.drain.verdicts.map((entry) => entry.verdict),
      "the second edit went on the line the first already went on, and was merged against the first as though another machine had written it",
    ).toEqual(["accepted", "accepted"]);
    expect(rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "my edit, twice\n",
    });
    expect(
      [...rows.values()].filter((row) =>
        (row.tags ?? []).includes(CONFLICTED_COPY_TAG),
      ),
    ).toEqual([]);
    const now = read(harness!, "Note.md");
    expect(now).toContain("title: NOTE");
    expect(now).toContain("my edit, twice");
    expect(now).toContain("marfa_version: 4");
  });

  it("a folder push counts every request it could not make", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b2";
    const { held } = await heldWhileRetitled("folder-push-unmade", id);
    put(harness!, "Note.md", held.replace("as read", "my edit"));
    expect((await harness!.folder.scan()).ok).toBe(true);
    const path = join(harness!.dir, ".invalid-upload");
    writeFileSync(path, "bytes");
    const queued = await harness!.folder
      .device()
      .putBlob(path, "text/plain\ninvalid");
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const attempts = pushed.value.drain.verdicts.filter(
      (v) => v.kind === "upload_blob",
    );
    expect(attempts).toHaveLength(1);
    expect(pushed.value.drain.unmade).toBe(attempts.length);
  });

  it("keeps a file as a conflicted copy once the server no longer holds the version its edit names", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b2";
    const { door, rows, held } = await heldWhileRetitled(
      "folder-version-thinned",
      id,
    );
    door.thin(id, 1);
    put(harness!, "Note.md", held.replace("as read", "my edit"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the edit was sent, on the version and fingerprint the record holds for its line.
    const [edit] = sentUpdates(harness!);
    expect([edit?.body.version, typeof edit?.body.fingerprint]).toEqual([
      1,
      "string",
    ]);
    expect(
      pushed.value.drain.verdicts.map((entry) => [entry.verdict, entry.reason]),
    ).toContainEqual(["blocked", "ancestor_unavailable"]);

    const again = await harness!.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(
      sentUpdates(harness!),
      "the edit was sent again on the version the copy holds, over content the file was never made from",
    ).toHaveLength(1);
    expect(rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "as read\n",
    });
    expect(
      door.conflictedCopies().map(([, row]) => row.properties.body),
      "the edit the server refused for its base was lost, or kept twice",
    ).toEqual(["my edit\n"]);
  });

  it("keeps a save from a line the folder wrote before the file's last answered edit as a conflicted copy", async () => {
    const id = "01a00000-0000-7000-8000-0000000000ba";
    const { rows, held } = await heldWhileRetitled(
      "folder-version-record-bound",
      id,
    );
    const now = read(harness!, "Note.md");
    put(harness!, "Note.md", now.replace("as read", "my edit"));
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness!).map((update) => update.body.version)).toEqual([
      2,
    ]);
    expect(read(harness!, "Note.md")).toContain("marfa_version: 3");

    put(harness!, "Note.md", held.replace("as read", "an old buffer"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentUpdates(harness!),
      "a buffer of a line the record let go went as an edit",
    ).toHaveLength(1);
    expect(
      pushed.value.scan.flagged.map((file) => [
        file.path,
        file.flag,
        file.reason,
      ]),
    ).toEqual([
      [
        "Note.md",
        "unproven",
        "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches",
      ],
    ]);
    expect(rows.get(id)?.properties.body).toBe("my edit\n");
    expect(
      [...rows.values()]
        .filter((row) => (row.tags ?? []).includes("conflicted-copy"))
        .map((row) => row.properties.body),
    ).toEqual(["an old buffer\n"]);
    expect(read(harness!, "Note.md")).toContain(`marfa_id: ${id}`);

    // The witness: a save of the original's file as the pull wrote it is sent.
    put(
      harness!,
      "Note.md",
      read(harness!, "Note.md").replace("my edit", "my edit, again"),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness!).at(-1)?.body.version).toBe(3);
    expect(rows.get(id)?.properties.body).toBe("my edit, again\n");
  });

  it("sends only what changed since an edit merged over another machine's change", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bb";
    const { rows, held } = await heldWhileRetitled(
      "folder-version-merged-diff",
      id,
      { status: "draft" },
    );
    const done = held.replace("status: draft", "status: done");
    put(harness!, "Note.md", done);
    // Drained with no pull after it, as a watch sends a save before it next pulls, so the file still holds the old title.
    expect((await harness!.folder.scan()).ok).toBe(true);
    expect((await harness!.folder.device().drain()).ok).toBe(true);
    expect(rows.get(id)).toMatchObject({
      version: 3,
      properties: { title: "NOTE", status: "done", body: "as read\n" },
    });
    expect(read(harness!, "Note.md")).not.toMatch(/^title: NOTE$/m);

    put(harness!, "Note.md", done.replace("status: done", "status: draft"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const last = sentUpdates(harness!).at(-1);
    expect(
      [
        last?.body.version,
        last?.body.properties,
        last?.body.properties_mode ?? "merge",
      ],
      "the save went whole, taking back the other machine's title, or dropped the status the person set back",
    ).toEqual([3, { status: "draft" }, "merge"]);
    expect(rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "as read\n",
      status: "draft",
    });
  });

  it("sends an edit on its version alone where the server gives no fingerprints, and says so", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bc";
    harness = await folderHarness("folder-fingerprints-withheld", {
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
      hydrate: false,
    });
    harness.server.fingerprintsWithheld = true;
    const rows = scriptFolderWrites(harness, {
      door: (door) => {
        // A fingerprint the device computes from a key's projection is never the server's.
        const update = door.update.bind(door);
        door.update = ((id, sent, options) =>
          update(
            id,
            sent.fingerprint === undefined
              ? sent
              : { ...sent, fingerprint: "not the server's" },
            options,
          )) as FolderDoor["update"];
      },
    });
    expect((await harness.folder.hydrate()).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    // The witness that a save names a fingerprint where the server gives them is "bases a stale file's edit on the version written in it".
    const written = read(harness, "Note.md");
    put(harness, "Note.md", written.replace("as read", "my edit"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    put(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("my edit", "my edit, again"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentUpdates(harness).map((update) => [
        update.body.version,
        "fingerprint" in update.body,
      ]),
      "a save from a file whose base the server gave no fingerprint for was held, or named one",
    ).toEqual([
      [1, false],
      [2, false],
    ]);
    expect(rows.get(id)?.properties.body).toBe("my edit, again\n");
    const status = await harness.folder.status();
    expect(status.ok && status.value.fingerprints_withheld).toBe(true);
    const said = await harness.folder.statusText();
    expect(said.ok && said.value).toContain(
      "the server gives no fingerprints, so the folder is not protected against restores",
    );
  });

  it("merges a file behind the copy, clearing nothing its lines left out", async () => {
    const id = "01a00000-0000-7000-8000-000000001491";
    const { door, held } = await heldWhileRetitled("folder-behind-merges", id, {
      status: "draft",
    });
    put(
      harness!,
      "Note.md",
      held.replace("status: draft\n", "").replace("as read", "my edit"),
    );
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [edit] = sentUpdates(harness!).filter((sent) => sent.id === id);
    expect(
      [edit?.body.version, edit?.body.properties_mode],
      "a file behind the copy went whole, so a line it never showed another machine's change of was cleared",
    ).toEqual([1, undefined]);
    expect(door.rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "my edit\n",
      status: "draft",
    });
    expect(read(harness!, "Note.md")).toMatch(/^status: draft$/m);
  });

  it("keeps a save whose line names a version the folder never wrote into the file as a conflicted copy", async () => {
    const id = "01a00000-0000-7000-8000-000000001493";
    harness = await folderHarness("folder-skipped-version", {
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
      events: [
        copyLiveReplay("3", [
          copyItemEvent(
            "3",
            "item.updated",
            wireItem({
              id,
              version: 3,
              properties: { title: "NOTE", body: "as read\n" },
            }),
          ),
        ]),
      ],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    door?.update(id, { properties: { title: "note" }, version: 1 });
    door?.update(id, { properties: { title: "NOTE" }, version: 2 });
    expect((await harness.folder.push()).ok).toBe(true);
    // The copy went from 1 to 3 and never held 2.
    const written = read(harness, "Note.md");
    expect(written).toContain("marfa_version: 3");
    put(
      harness,
      "Note.md",
      written
        .replace("marfa_version: 3", "marfa_version: 2")
        .replace("as read", "my edit"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentUpdates(harness).filter((sent) => sent.id === id),
      "a line the folder never wrote into the file went as an edit, though nothing shows what that version held",
    ).toEqual([]);
    expect(
      pushed.value.scan.flagged.map((file) => [
        file.path,
        file.flag,
        file.reason,
      ]),
    ).toEqual([
      [
        "Note.md",
        "unproven",
        "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches",
      ],
    ]);
    expect(door?.rows.get(id)?.properties.body).toBe("as read\n");
    expect(
      door?.conflictedCopies().map(([, row]) => row.properties.body),
    ).toEqual(["my edit\n"]);
    expect(read(harness, "Note.md")).toContain(`marfa_id: ${id}`);

    // The witness: the same edit on the line the folder wrote is sent.
    put(harness, "Note.md", written.replace("as read", "my edit"));
    const sent = await harness.folder.push();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    const [edit] = sentUpdates(harness).filter((sent) => sent.id === id);
    expect(edit?.body.version).toBe(3);
    expect(door?.rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "my edit\n",
    });
  });

  it("sends a save after a refused edit as behind, keeping what another machine changed or added", async () => {
    const id = "01a00000-0000-7000-8000-000000001492";
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-refused-then-behind", {
      settings: { query: { types: ["core.note", "core.bookmark"] } },
      items: {
        "core.note": [
          {
            item: {
              id,
              properties: { title: "T", body: "as read\n", status: "draft" },
            },
          },
        ],
      },
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    const update = door!.update.bind(door!);
    door!.update = ((...args: Parameters<FolderDoor["update"]>) =>
      args[1].retype === true
        ? refusal(403, "type_not_permitted", "no bookmarks")
        : update(...args)) as FolderDoor["update"];
    expect((await harness.folder.pull()).ok).toBe(true);
    const retyped = read(harness, "T.md").replace(
      "type: core.note",
      "type: core.bookmark",
    );
    writeFileSync(join(harness.dir, "T.md"), retyped);
    expect((await harness.folder.push()).ok).toBe(true);
    edges.logItem(
      "item.updated",
      update(id, {
        properties: { status: "done", extra: "theirs" },
        version: 1,
      }),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    writeFileSync(
      join(harness.dir, "T.md"),
      retyped
        .replace("type: core.bookmark", "type: core.note")
        .replace("as read", "my edit"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      door!.rows.get(id)?.properties,
      "the save after the refusal went on a version the file never saw, reverting or clearing another machine's change",
    ).toEqual({
      title: "T",
      body: "my edit\n",
      status: "done",
      extra: "theirs",
    });
  });

  it("keeps a save from an edit's own line as a conflicted copy once a pull wrote the file over that edit", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b9";
    harness = await folderHarness("folder-version-spent-under-pull", {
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
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "Note", body: "as read\n", extra: "theirs" },
            }),
          ),
        ]),
      ],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");
    door!.update(id, { properties: { extra: "theirs" }, version: 1 });
    const update = door!.update.bind(door!);
    let failed = false;
    door!.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (failed) return update(...args);
      failed = true;
      return refusal(503, "service_unavailable", "later");
    }) as FolderDoor["update"];

    const first = held.replace("as read", "mine");
    put(harness, "Note.md", first);
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the pull wrote the file over the waiting edit.
    expect(read(harness, "Note.md")).toContain("marfa_version: 2");

    const sent = sentUpdates(harness).length;
    put(harness, "Note.md", first.replace("mine", "mine, more"));
    const more = await harness.folder.push();
    expect(more.ok, JSON.stringify(more)).toBe(true);
    if (!more.ok) return;
    // The witness: the same push sent the waiting edit again.
    expect(
      sentUpdates(harness)
        .slice(sent)
        .map((sent) => (sent.body.properties as Record<string, unknown>).body),
    ).toEqual(["mine\n"]);
    expect(
      more.value.scan.flagged.map((file) => [
        file.path,
        file.flag,
        file.reason,
      ]),
      "a buffer of the edit's own line, which the pull wrote content over, can be from before the edit",
    ).toEqual([
      [
        "Note.md",
        "unproven",
        "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches",
      ],
    ]);
    expect(rows.get(id)?.properties.body).toBe("mine\n");
    expect(
      door!.conflictedCopies().map(([, row]) => row.properties.body),
    ).toEqual(["mine, more\n"]);
  });

  it("sends nothing for a save that changes only the version line", async () => {
    const id = "01a00000-0000-7000-8000-0000000000ba";
    harness = await folderHarness("folder-version-line-only", {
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
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");
    const mine = held.replace("as read", "mine");
    put(harness, "Note.md", mine);
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the line was rewritten under the editor.
    expect(read(harness, "Note.md")).toContain("marfa_version: 2");

    for (const saved of [
      mine,
      mine.replace("marfa_version: 1", "marfa_version: 99"),
    ]) {
      put(harness, "Note.md", saved);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    }
    expect(
      sentUpdates(harness).map((update) => update.body.version),
      "a save that changed only the version line sent an edit, and each such save moves the version again",
    ).toEqual([1]);
    expect(rows.get(id)?.version).toBe(2);

    put(
      harness,
      "Note.md",
      mine
        .replace("marfa_version: 1", "marfa_version: 99")
        .replace("mine", "mine, more"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness).at(-1)?.body.version).toBe(2);
    expect(rows.get(id)?.properties.body).toBe("mine, more\n");
  });

  it("writes the line into a file saved without one, once its edit lands", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bb";
    harness = await folderHarness("folder-version-line-restored", {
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
    const held = read(harness, "Note.md");
    // The witness: the pull wrote a line to take out.
    expect(held).toContain("marfa_version: 1\n");
    put(
      harness,
      "Note.md",
      held.replace("marfa_version: 1\n", "").replace("as read", "mine"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      read(harness, "Note.md"),
      "a file saved without its line never got it back once its edit landed",
    ).toContain("marfa_version: 2");
  });

  it("does not rewrite a file for its version line alone", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b3";
    const row = (version: number, body: string, occurred_at?: string) =>
      copyItemEvent(
        String(version),
        "item.updated",
        wireItem({
          id,
          version,
          properties: { title: "Note", body },
          ...(occurred_at === undefined ? {} : { occurred_at }),
        }),
      );
    harness = await folderHarness("folder-version-line-alone", {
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
      events: [
        ...checkedThenCaught(
          copyLiveReplay("2", [
            row(2, "as read\n", "2026-09-19T00:00:00.000Z"),
          ]),
        ),
        ...checkedThenCaught(copyLiveReplay("2", [])),
        copyLiveReplay("4", [row(4, "theirs\n", "2026-09-19T00:00:00.000Z")]),
      ],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Note.md");
    expect(written).toContain("marfa_version: 1");

    door?.update(id, { occurred_at: "2026-09-19T00:00:00.000Z", version: 1 });
    const moved = await harness.folder.push();
    expect(moved.ok, JSON.stringify(moved)).toBe(true);
    if (!moved.ok) return;
    expect(
      moved.value.catch_up.caught_up?.applied,
      "the catch-up never moved the copy, so a file left alone proves nothing",
    ).toBe(1);
    expect(
      [read(harness, "Note.md"), moved.value.pull?.rewritten],
      "the pull wrote the file for its version line alone, which wakes every editor holding it for nothing",
    ).toEqual([written, 0]);

    const mine = written.replace("as read", "mine");
    put(harness, "Note.md", mine);
    expect((await harness.folder.scan()).ok).toBe(true);
    const waiting = await harness.folder.pull();
    expect(
      [read(harness, "Note.md"), waiting.ok && waiting.value.rewritten],
      "the pull wrote the line before the file's own edit landed",
    ).toEqual([mine, 0]);

    const landed = await harness.folder.push();
    expect(landed.ok, JSON.stringify(landed)).toBe(true);
    if (!landed.ok) return;
    expect(
      read(harness, "Note.md"),
      "the line was left behind the file's own edit, so the next edit is merged against this one as though another machine wrote it",
    ).toBe(
      written
        .replace("as read", "mine")
        .replace(
          "marfa_version: 1",
          'marfa_version: 3\noccurred_at: "2026-09-19T00:00:00.000Z"',
        ),
    );

    door?.update(id, { properties: { body: "theirs\n" }, version: 3 });
    const theirs = await harness.folder.push();
    expect(theirs.ok, JSON.stringify(theirs)).toBe(true);
    expect(read(harness, "Note.md")).toContain("theirs");
    expect(read(harness, "Note.md")).toContain("marfa_version: 4");
  });

  it("rewrites the line once its own edit lands, where a pull wrote the file while that edit waited", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b4";
    harness = await folderHarness("folder-version-written-while-waiting", {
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
      events: [
        ...checkedThenCaught(
          copyLiveReplay("2", [
            copyItemEvent(
              "2",
              "item.updated",
              wireItem({
                id,
                version: 2,
                properties: {
                  title: "Note",
                  body: "as read\n",
                  extra: "theirs",
                },
              }),
            ),
          ]),
        ),
        copyLiveReplay("3", []),
      ],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Note.md");
    door!.update(id, { properties: { extra: "theirs" }, version: 1 });
    const update = door!.update.bind(door!);
    let failed = false;
    door!.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (failed) return update(...args);
      failed = true;
      return refusal(503, "service_unavailable", "later");
    }) as FolderDoor["update"];

    put(harness, "Note.md", written.replace("as read", "mine"));
    const waiting = await harness.folder.push();
    expect(waiting.ok, JSON.stringify(waiting)).toBe(true);
    // The witness: the pull wrote the file over the waiting edit.
    expect(read(harness, "Note.md")).toContain("extra: theirs");
    expect(read(harness, "Note.md")).toContain("mine");
    expect(read(harness, "Note.md")).toContain("marfa_version: 2");

    const landed = await harness.folder.push();
    expect(landed.ok, JSON.stringify(landed)).toBe(true);
    expect(rows.get(id)?.version).toBe(3);
    expect(
      read(harness, "Note.md"),
      "the line stayed behind the file's own edit, so the next edit is merged against it as though another machine wrote it",
    ).toContain("marfa_version: 3");

    put(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("mine", "mine, more"),
    );
    const more = await harness.folder.push();
    expect(more.ok, JSON.stringify(more)).toBe(true);
    expect(more.ok && more.value.drain.verdicts.map((v) => v.verdict)).toEqual([
      "accepted",
    ]);
    expect(rows.get(id)?.properties.body).toBe("mine, more\n");
    expect(door!.conflictedCopies()).toEqual([]);
  });

  it("keeps the line a pull wrote over a waiting edit spent, once that edit lands", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bd";
    const properties = { title: "Note", body: "as read\n" };
    harness = await folderHarness("folder-version-pulled-over-waiting", {
      items: { "core.note": [{ item: { id, version: 1, properties } }] },
      events: [
        ...checkedThenCaught(
          copyLiveReplay("2", [
            copyItemEvent(
              "2",
              "item.updated",
              wireItem({
                id,
                version: 2,
                properties: { ...properties, extra: "theirs" },
              }),
            ),
          ]),
        ),
        ...checkedThenCaught(copyLiveReplay("2", [])),
        copyLiveReplay("4", [
          copyItemEvent(
            "4",
            "item.updated",
            wireItem({
              id,
              version: 4,
              properties: {
                ...properties,
                body: "mine\n",
                extra: "theirs",
                later: "theirs too",
              },
            }),
          ),
        ]),
      ],
    });
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const written = read(harness, "Note.md");
    door!.update(id, { properties: { extra: "theirs" }, version: 1 });
    const update = door!.update.bind(door!);
    let failed = false;
    door!.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (failed) return update(...args);
      failed = true;
      return refusal(503, "service_unavailable", "later");
    }) as FolderDoor["update"];

    put(harness, "Note.md", written.replace("as read", "mine"));
    expect((await harness.folder.push()).ok).toBe(true);
    const buffer = read(harness, "Note.md");
    expect(buffer).toContain("mine");
    expect(buffer).toContain("marfa_version: 2");

    const landed = await harness.folder.push();
    expect(landed.ok, JSON.stringify(landed)).toBe(true);
    expect(rows.get(id)?.version).toBe(3);
    door!.update(id, { properties: { later: "theirs too" }, version: 3 });
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the file on disk no longer shows the buffer's line.
    expect(read(harness, "Note.md")).toContain("marfa_version: 4");

    put(harness, "Note.md", buffer.replace("mine", "mine, more"));
    const more = await harness.folder.push();
    expect(more.ok, JSON.stringify(more)).toBe(true);
    expect(
      sentUpdates(harness).at(-1)?.body.version,
      "a save from the buffer the pull wrote over the waiting edit was not based on that edit's answer",
    ).toBe(3);
    expect(door!.conflictedCopies()).toEqual([]);
    expect(rows.get(id)?.properties).toMatchObject({
      body: "mine, more\n",
      later: "theirs too",
    });
  });

  async function spentLineHarness(
    label: string,
    id: string,
  ): Promise<{
    door: FolderDoor;
    edges: EdgeDoor;
    rows: Map<string, DoorItem>;
    update: FolderDoor["update"];
  }> {
    const edges = new EdgeDoor();
    harness = await folderHarness(label, {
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
    const rows = scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    return { door: door!, edges, rows, update: door!.update.bind(door!) };
  }

  it("takes back the line a pull wrote over a waiting edit when that edit is refused", async () => {
    const id = "01a00000-0000-7000-8000-0000000000be";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-pulled-then-refused",
      id,
    );
    const written = read(harness!, "Note.md");
    edges.logItem(
      "item.updated",
      update(id, { properties: { extra: "theirs" }, version: 1 }),
    );
    const answers_: Answer[] = [
      refusal(503, "service_unavailable", "later"),
      refusal(422, "validation_failed", "not this"),
    ];
    door.update = ((...args: Parameters<FolderDoor["update"]>) =>
      answers_.shift() ?? update(...args)) as FolderDoor["update"];

    put(harness!, "Note.md", written.replace("as read", "mine"));
    expect((await harness!.folder.push()).ok).toBe(true);
    // The witness: the pull wrote the file at v2 over the waiting edit.
    const buffer = read(harness!, "Note.md");
    expect(buffer).toContain("marfa_version: 2");
    expect(buffer).toContain("mine");
    const refused = await harness!.folder.push();
    expect(
      refused.ok && refused.value.drain.verdicts.map((entry) => entry.reason),
    ).toEqual(["validation_failed"]);

    edges.logItem(
      "item.updated",
      update(id, { properties: { later: "theirs too" }, version: 2 }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    put(harness!, "Note.md", buffer.replace("mine", "mine, mended"));
    const mended = await harness!.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    expect(
      sentUpdates(harness!).at(-1)?.body.version,
      "the line the pull wrote over an edit the server then refused stayed spent, so a save from that buffer went over another machine's change unmerged",
    ).toBe(2);
  });

  it("lifts no answered edit's line when a pull writes over a waiting one, a conflicted edit's included", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c2";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-conflicted-not-lifted",
      id,
    );
    const lineOf = (text: string) =>
      Number(/^marfa_version: (\d+)$/m.exec(text)?.[1]);
    const held = read(harness!, "Note.md");
    edges.logItem(
      "item.updated",
      update(id, { properties: { body: "theirs\n" }, version: 1 }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);

    put(harness!, "Note.md", held.replace("as read", "mine"));
    const collided = await harness!.folder.push();
    // The witness: the first edit was answered conflicted.
    expect(
      collided.ok &&
        collided.value.drain.verdicts.map((entry) => entry.verdict),
    ).toContain("conflicted");

    const answers_: Answer[] = [
      refusal(503, "service_unavailable", "later"),
      refusal(422, "validation_failed", "not this"),
    ];
    door.update = ((...args: Parameters<FolderDoor["update"]>) =>
      answers_.shift() ?? update(...args)) as FolderDoor["update"];
    const current = read(harness!, "Note.md");
    put(harness!, "Note.md", current.replace(/\n$/, "\nsecond\n"));
    const version = () => door.rows.get(id)?.version ?? 0;
    edges.logItem(
      "item.updated",
      update(id, { properties: { extra: "theirs" }, version: version() }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    const buffer = read(harness!, "Note.md");
    expect(buffer).toContain("second");
    const refused = await harness!.folder.push();
    expect(
      refused.ok && refused.value.drain.verdicts.map((entry) => entry.reason),
    ).toEqual(["validation_failed"]);

    edges.logItem(
      "item.updated",
      update(id, { properties: { later: "theirs too" }, version: version() }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    put(harness!, "Note.md", buffer.replace("second", "second, mended"));
    const mended = await harness!.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    expect(
      sentUpdates(harness!).at(-1)?.body.version,
      "a conflicted edit's line, lifted by a pull written over a later edit the server refused, stayed spent, so the mended save went over another machine's change unmerged",
    ).toBe(lineOf(buffer));
  });

  it("lifts no dead edit's line when a pull writes over a later waiting one", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c3";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-dead-not-lifted",
      id,
    );
    const lineOf = (text: string) =>
      Number(/^marfa_version: (\d+)$/m.exec(text)?.[1]);
    const version = () => door.rows.get(id)?.version ?? 0;
    const held = read(harness!, "Note.md");
    door.update = (() => ({
      kind: "json",
      status: 200,
      body: "not json at all",
    })) as unknown as FolderDoor["update"];
    put(harness!, "Note.md", held.replace("as read", "first"));
    let dead = false;
    for (let pass = 0; pass < 6 && !dead; pass += 1) {
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      dead =
        pushed.ok &&
        pushed.value.drain.verdicts.some((entry) => entry.verdict === "dead");
    }
    // The witness: the first edit died, its line kept spent.
    expect(dead).toBe(true);
    expect(read(harness!, "Note.md")).toContain("first");

    const answers_: Answer[] = [
      refusal(503, "service_unavailable", "later"),
      refusal(422, "validation_failed", "not this"),
    ];
    door.update = ((...args: Parameters<FolderDoor["update"]>) =>
      answers_.shift() ?? update(...args)) as FolderDoor["update"];
    put(
      harness!,
      "Note.md",
      read(harness!, "Note.md").replace(/\n$/, "\nsecond\n"),
    );
    edges.logItem(
      "item.updated",
      update(id, { properties: { extra: "theirs" }, version: version() }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    const buffer = read(harness!, "Note.md");
    expect(buffer).toContain("second");
    expect(lineOf(buffer)).toBe(version());
    expect(buffer).toContain("first");
    const refused = await harness!.folder.push();
    expect(
      refused.ok && refused.value.drain.verdicts.map((entry) => entry.reason),
    ).toEqual(["validation_failed"]);

    edges.logItem(
      "item.updated",
      update(id, { properties: { later: "theirs too" }, version: version() }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    put(harness!, "Note.md", buffer.replace("second", "second, mended"));
    const mended = await harness!.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    expect(
      sentUpdates(harness!).at(-1)?.body.properties,
      "a dead edit's line, lifted by a pull written over a later edit the server refused, stayed spent, so the mended save went over another machine's change",
    ).toEqual({ body: "first\nsecond, mended\n" });
    expect(door.rows.get(id)?.properties).toMatchObject({
      extra: "theirs",
      later: "theirs too",
      body: "first\nsecond, mended\n",
    });
  });

  it("keeps the line a pull wrote over an edit queued outside the file spent, once that edit lands", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bf";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-pulled-over-device-edit",
      id,
    );
    let failed = false;
    door.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (failed) return update(...args);
      failed = true;
      return refusal(503, "service_unavailable", "later");
    }) as FolderDoor["update"];
    const queued = await harness!.folder
      .device()
      .update(id, { properties: { status: "set here" }, version: 1 });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    edges.logItem(
      "item.updated",
      update(id, { properties: { extra: "theirs" }, version: 1 }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    // The witness: the pull wrote the file over the waiting edit.
    const buffer = read(harness!, "Note.md");
    expect(buffer).toContain("marfa_version: 2");
    expect(buffer).toContain("status: set here");
    const landed = await harness!.folder.push();
    expect(landed.ok, JSON.stringify(landed)).toBe(true);
    expect(read(harness!, "Note.md")).toContain("marfa_version: 3");

    put(harness!, "Note.md", buffer.replace("as read", "mine"));
    const saved = await harness!.folder.push();
    expect(saved.ok, JSON.stringify(saved)).toBe(true);
    expect(
      sentUpdates(harness!).at(-1)?.body.version,
      "a save from the buffer a pull wrote over an edit queued outside the file went on the line before that edit, as though another machine wrote it",
    ).toBe(3);
  });

  it("keeps a save from a dead edit's line as a conflicted copy, since the server may have taken it", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c0";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-dead-spent",
      id,
    );
    const held = read(harness!, "Note.md");
    let applied = false;
    door.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (!applied) {
        applied = true;
        edges.logItem("item.updated", update(...args));
      }
      return { kind: "json", status: 200, body: "not json at all" };
    }) as FolderDoor["update"];
    put(harness!, "Note.md", held.replace("as read", "first"));
    const verdicts: string[] = [];
    for (let pass = 0; pass < 6 && !verdicts.includes("dead"); pass += 1) {
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (pushed.ok) {
        verdicts.push(
          ...pushed.value.drain.verdicts.map((entry) => String(entry.verdict)),
        );
      }
    }
    // The witness: the edit died, and the server holds it.
    expect(verdicts).toContain("dead");
    door.update = update;
    edges.logItem(
      "item.updated",
      update(id, { properties: { later: "theirs" }, version: 2 }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(read(harness!, "Note.md")).toContain("marfa_version: 3");

    const sent = sentUpdates(harness!).length;
    put(harness!, "Note.md", held.replace("as read", "first, then more"));
    const more = await harness!.folder.push();
    expect(more.ok, JSON.stringify(more)).toBe(true);
    if (!more.ok) return;
    expect(
      more.value.scan.flagged.map((file) => [
        file.path,
        file.flag,
        file.reason,
      ]),
      "a save after an edit that died was based on the line before it",
    ).toEqual([
      [
        "Note.md",
        "unproven",
        "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches",
      ],
    ]);
    expect(sentUpdates(harness!).slice(sent)).toEqual([]);
    expect(
      door.conflictedCopies().map(([, row]) => row.properties.body),
    ).toEqual(["first, then more\n"]);
  });

  it("takes back a dead edit's line once, released, the server refuses it", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c1";
    const { door, edges, update } = await spentLineHarness(
      "folder-version-dead-released-refused",
      id,
    );
    const held = read(harness!, "Note.md");
    door.update = (() => ({
      kind: "json",
      status: 200,
      body: "not json at all",
    })) as unknown as FolderDoor["update"];
    put(harness!, "Note.md", held.replace("as read", "first"));
    let dead: string | undefined;
    for (let pass = 0; pass < 6 && dead === undefined; pass += 1) {
      const pushed = await harness!.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (pushed.ok) {
        dead = pushed.value.drain.verdicts.find(
          (entry) => entry.verdict === "dead",
        )?.id;
      }
    }
    // The witness: the edit died, is released, and is then refused.
    expect(dead).toBeDefined();
    door.update = (() =>
      refusal(422, "validation_failed", "not this")) as FolderDoor["update"];
    const released = await harness!.folder.device().release({ id: dead! });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    const refused = await harness!.folder.push();
    expect(
      refused.ok && refused.value.drain.verdicts.map((entry) => entry.reason),
    ).toEqual(["validation_failed"]);
    door.update = update;

    edges.logItem(
      "item.updated",
      update(id, { properties: { extra: "theirs" }, version: 1 }),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    put(harness!, "Note.md", held.replace("as read", "first, mended"));
    const mended = await harness!.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    expect(
      sentUpdates(harness!).at(-1)?.body.version,
      "a refused edit, released after it died, kept its line spent, so the next save went over another machine's change unmerged",
    ).toBe(1);
  });

  it("keeps a line an edit spent spent after the pull rewrites it", async () => {
    const id = "01a00000-0000-7000-8000-0000000000b5";
    harness = await folderHarness("folder-version-spent-rewritten", {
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
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");

    put(harness, "Note.md", held.replace("as read", "first"));
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the own edit landed and the pull wrote its line.
    expect(read(harness, "Note.md")).toContain("marfa_version: 2");

    put(harness, "Note.md", held.replace("as read", "first, then more"));
    const again = await harness.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(
      sentUpdates(harness).map((update) => update.body.version),
      "the second save went on the line the first already spent, and was merged against the first as though another machine wrote it",
    ).toEqual([1, 2]);
    expect(rows.get(id)?.properties.body).toBe("first, then more\n");
    expect(door!.conflictedCopies()).toEqual([]);
  });

  it("keeps the line a landed edit spent when a later edit from the same buffer is refused", async () => {
    const id = "01a00000-0000-7000-8000-0000000000bc";
    harness = await folderHarness("folder-version-spent-refused", {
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
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const held = read(harness, "Note.md");

    put(harness, "Note.md", held.replace("as read", "first"));
    expect((await harness.folder.push()).ok).toBe(true);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2");

    const update = door!.update.bind(door!);
    let refused = false;
    door!.update = ((...args: Parameters<FolderDoor["update"]>) => {
      if (refused) return update(...args);
      refused = true;
      return refusal(422, "validation_failed", "not this");
    }) as FolderDoor["update"];
    put(harness, "Note.md", held.replace("as read", "first, then wrong"));
    const wrong = await harness.folder.push();
    // The witness: the second save reached the server and was refused.
    expect(
      wrong.ok && wrong.value.drain.verdicts.map((entry) => entry.reason),
    ).toEqual(["validation_failed"]);

    put(harness, "Note.md", held.replace("as read", "first, then more"));
    const mended = await harness.folder.push();
    expect(mended.ok, JSON.stringify(mended)).toBe(true);
    expect(
      sentUpdates(harness).map((sent) => sent.body.version),
      "the refused save took away the line the landed first save spent, so the third went on the first's base and was merged against it as though another machine wrote it",
    ).toEqual([1, 2, 2]);
    expect(rows.get(id)?.properties.body).toBe("first, then more\n");
    expect(door!.conflictedCopies()).toEqual([]);
  });

  it("defers a delete past the rename grace", async () => {
    harness = await folderHarness("folder-delete-grace");
    scriptFolderWrites(harness);
    put(harness, "going.md", "---\ntitle: Going\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);

    rmSync(join(harness.dir, "going.md"));
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.missing,
      "the missing file was not journaled, so nothing is watching for the other half of the rename",
    ).toBe(1);
    expect(
      scanned.value.deleted,
      "the delete went at once, so every rename removes the item it renamed",
    ).toBe(0);
    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      queued.value.some((row) => row.kind === "delete_item"),
      "a delete was queued inside the grace, so the queue holds it whether or not the rename completes",
    ).toBe(false);

    // A real rename, so the identity carries over: a new file never matches the remembered identity, and the assertion would then ride on the grace not having elapsed.
    rmSync(join(harness.dir, "going.md"), { force: true });
    writeFileSync(
      join(harness.dir, "going.md"),
      "---\ntitle: Going\n---\nbody\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);
    renameSync(join(harness.dir, "going.md"), join(harness.dir, "arrived.md"));
    const renamed = await harness.folder.scan();
    expect(renamed.ok).toBe(true);
    if (!renamed.ok) return;
    expect(
      renamed.value.renamed,
      "the file was not followed as a rename, so the assertion below is about the grace rather than about the folder noticing the other half arrived",
    ).toBe(1);
    const after = await harness.folder.device().queue();
    expect(after.ok).toBe(true);
    if (!after.ok) return;
    expect(
      after.value.some((row) => row.kind === "delete_item"),
      "the rename completed and the delete went anyway, so the grace records the delete and sends it regardless",
    ).toBe(false);
    // Past the grace, which separates a journal row that was cleared from one still waiting: the scan above only says nothing was sent yet.
    await pastTheGrace();
    expect((await harness.folder.scan()).ok).toBe(true);
    const swept = await harness.folder.device().queue();
    expect(swept.ok).toBe(true);
    expect(
      swept.ok && swept.value.some((row) => row.kind === "delete_item"),
      "the rename completed and a delete went anyway once the grace ran out, so the journal the rename should have cleared survived it",
    ).toBe(false);
  });

  it("takes the old path out of the journal when the file comes back under a new name", async () => {
    harness = await folderHarness("folder-rename-after-journal");
    scriptFolderWrites(harness);
    put(harness, "going.md", "---\ntitle: Going\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);

    // The file leaves, the scan journals its path, and it arrives renamed with that row standing, so the clear in the rename arm is under test; a dot-led directory keeps the identity (`folder-files/identity-rename`) and the walk does not enter it.
    mkdirSync(join(harness.dir, ".stash"), { recursive: true });
    renameSync(
      join(harness.dir, "going.md"),
      join(harness.dir, ".stash", "going.md"),
    );
    const missing = await harness.folder.scan();
    expect(missing.ok).toBe(true);
    if (!missing.ok) return;
    expect(
      missing.value.missing,
      "the path the file left was not journaled, so there is no journal row for the rename to clear and the rest of this is about nothing",
    ).toBe(1);

    renameSync(
      join(harness.dir, ".stash", "going.md"),
      join(harness.dir, "arrived.md"),
    );
    const renamed = await harness.folder.scan();
    expect(renamed.ok).toBe(true);
    if (!renamed.ok) return;
    expect(
      renamed.value.renamed,
      "the arrival was not followed as a rename, so nothing reached the arm that clears the old path's journal",
    ).toBe(1);

    // Past the grace, which is the only thing that tells a journal row that was cleared from one still waiting.
    await pastTheGrace();
    expect((await harness.folder.scan()).ok).toBe(true);
    const swept = await harness.folder.device().queue();
    expect(swept.ok).toBe(true);
    expect(
      swept.ok && swept.value.some((row) => row.kind === "delete_item"),
      "the rename left the old path in the journal, so the grace turned a move into a delete of the item that had just moved",
    ).toBe(false);
    expect(
      existsSync(join(harness.dir, "arrived.md")),
      "the file is not in the folder, so the assertion above is about a delete that was right",
    ).toBe(true);
  });

  it("takes a file out of the journal when it comes back under its own name", async () => {
    harness = await folderHarness("folder-journal-return");
    scriptFolderWrites(harness);
    const text = "---\ntitle: Restored\n---\nbody\n";
    put(harness, "note.md", text);
    expect((await harness.folder.push()).ok).toBe(true);
    const bound = read(harness, "note.md");

    rmSync(join(harness.dir, "note.md"));
    const missing = await harness.folder.scan();
    expect(missing.ok).toBe(true);
    if (!missing.ok) return;
    expect(
      missing.value.missing,
      "the file was not journaled at all, so the rest of this is about a journal row that was never written",
    ).toBe(1);

    writeFileSync(join(harness.dir, "note.md"), bound);
    expect((await harness.folder.scan()).ok).toBe(true);

    // Past the grace, and asserted rather than waited for: the scan that sweeps is the one that would send the delete.
    await pastTheGrace();
    expect((await harness.folder.scan()).ok).toBe(true);

    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      queued.value.filter((row) => row.kind === "delete_item"),
      "the folder deleted an item whose file is sitting on the disk, because nothing took the path out of the journal when it came back — and the next scan then makes the file a new item with none of its edges",
    ).toEqual([]);
    expect(
      existsSync(join(harness.dir, "note.md")),
      "the file is not there, so the assertion above is about a delete that was right",
    ).toBe(true);
  });

  it("journals a delete that happened while it was not running", async () => {
    harness = await folderHarness("folder-delete-offline");
    scriptFolderWrites(harness);
    put(harness, "gone.md", "---\ntitle: Gone\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);

    rmSync(join(harness.dir, "gone.md"));
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.missing,
      "a tracked file absent at startup was not journaled, so a delete made while the folder was off is never sent and the item stays forever",
    ).toBe(1);

    // Waited for rather than slept through: the grace is the folder's, and a fixture that guessed at it would pass on the guess.
    await vi.waitFor(
      async () => {
        const swept = await harness?.folder.scan();
        expect(swept?.ok).toBe(true);
        const queued = await harness?.folder.device().queue();
        expect(queued?.ok).toBe(true);
        expect(
          queued?.ok === true &&
            queued.value.some((row) => row.kind === "delete_item"),
          "the grace ran out and the journaled delete was never sent",
        ).toBe(true);
      },
      { timeout: 20_000, interval: 500 },
    );
  });
});

describe("a file that is not a document", () => {
  const photo = Buffer.from([
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1,
  ]);
  const settings = {
    query: { types: ["core.note", "core.file"] },
    defaults: { type: "core.note" },
  };

  it("pushes a file that is not a document as a file item, its bytes uploaded first", async () => {
    harness = await folderHarness("folder-file-push", { settings });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "photo.png"), photo);
    put(harness, "note.md", "---\ntitle: A note\n---\nbeside a photo\n");
    writeFileSync(join(harness.dir, "blank.png"), Buffer.alloc(0));
    writeFileSync(join(harness.dir, "song.mp3"), Buffer.from("ID3 a song"));
    writeFileSync(join(harness.dir, "report.html"), "<p>a page</p>");
    writeFileSync(join(harness.dir, "OLD.HTM"), "<p>an old page</p>");
    const scanned = await harness.folder.scan();
    expect(
      scanned.ok,
      `the folder could not scan: ${JSON.stringify(scanned)}`,
    ).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.created,
      "the photo was not pushed, so a file dropped beside the notes never leaves the machine",
    ).toBe(5);
    expect(
      scanned.value.skipped,
      "an empty file was pushed, and the server refuses an empty blob",
    ).toBe(1);
    const waiting = await harness.folder.device().queue();
    expect(waiting.ok).toBe(true);
    if (!waiting.ok) return;
    const photoUpload = waiting.value.find(
      (row) => row.kind === "upload_blob" && row.blob === hashOf(photo),
    );
    expect(
      waiting.value.some(
        (row) =>
          row.kind === "create_item" &&
          row.depends_on.includes(photoUpload?.id ?? "none"),
      ),
      "the photo's file item does not wait on its upload, so it can reach the server naming bytes the server has not been sent",
    ).toBe(true);
    const pushed = await harness.folder.push();
    expect(
      pushed.ok,
      `the folder could not push: ${JSON.stringify(pushed)}`,
    ).toBe(true);
    if (!pushed.ok) return;
    expect(sentTitles(harness)).not.toContain("blank.png");
    expect(
      sentCreates(harness).find(
        (create) =>
          (create.properties as Record<string, unknown>).title === "song.mp3",
      )?.type,
      "a file whose subtype the server does not register was not pushed as a file",
    ).toBe("core.file");
    for (const page of ["report.html", "OLD.HTM"]) {
      expect(
        sentCreates(harness).find(
          (create) =>
            (create.properties as Record<string, unknown>).title === page,
        )?.type,
        `${page} was not pushed as a Web Page`,
      ).toBe("core.file.webpage");
    }
    const db = new DatabaseSync(join(harness.dir, ".marfa", "core.sqlite"), {
      readOnly: true,
    });
    const presentation = (path: string) =>
      (
        db
          .prepare("SELECT presentation FROM folder_files WHERE path = ?")
          .get(path) as { presentation: string | null } | undefined
      )?.presentation;
    try {
      expect(presentation("note.md")).toEqual(expect.any(String));
      for (const path of ["photo.png", "song.mp3"])
        expect(
          presentation(path),
          `${path} is bound with a text copy of its bytes, so the folder's store grows with every file item`,
        ).toBeNull();
    } finally {
      db.close();
    }

    const file = sentCreates(harness).find(
      (create) =>
        (create.properties as Record<string, unknown>).title === "photo.png",
    );
    expect(
      file,
      "no item was created for the photo under its path",
    ).toBeDefined();
    expect(file?.type).toBe("core.file.image");
    expect(
      edges.placements(harness.settings.id).get(String(file?.id)),
      "a file item made in the folder went without its placement",
    ).toBe("photo.png");
    const fileId = String(file?.id);
    expect(
      [typeof file?.id, file?.source_id],
      "the file item's create carried no id of the device's own, or carried a natural key",
    ).toEqual(["string", undefined]);
    expect(file?.properties).toMatchObject({
      blob_ref: hashOf(photo),
      mime_type: "image/png",
      title: "photo.png",
    });
    const order = harness.server.requests
      .filter((request) => request.method === "POST")
      .map((request) =>
        request.pathname === "/items"
          ? `/items ${String((JSON.parse(request.body) as { properties: { title?: string } }).properties.title)}`
          : request.pathname,
      );
    expect(
      order.indexOf("/blobs"),
      "the file item went out before the bytes it names",
    ).toBeLessThan(order.indexOf("/items photo.png"));
    expect(
      harness.server.requests.some(
        (request) =>
          request.pathname === "/blobs" && photo.equals(request.raw ?? ""),
      ),
      "the photo's bytes were never uploaded",
    ).toBe(true);
    expect(
      readFileSync(join(harness.dir, "photo.png")),
      "the pull that ended the push rewrote the photo",
    ).toEqual(photo);

    const edited = Buffer.concat([photo, Buffer.from([2])]);
    writeFileSync(join(harness.dir, "photo.png"), edited);
    expect((await harness.folder.scan()).ok).toBe(true);
    const updating = await harness.folder.device().queue();
    expect(updating.ok).toBe(true);
    if (!updating.ok) return;
    const editUpload = updating.value.find(
      (row) => row.kind === "upload_blob" && row.blob === hashOf(edited),
    );
    expect(
      updating.value.find(
        (row) => row.kind === "update_item" && row.verdict === null,
      )?.depends_on,
      "the update naming new bytes does not wait on their upload",
    ).toContain(editUpload?.id);
    const again = await harness.folder.push();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(
      harness.server.requests.filter((request) => request.method === "PATCH")
        .length,
    ).toBeGreaterThan(0);
    const uploads = harness.server.requests.filter(
      (request) => request.pathname === "/blobs",
    );
    expect(uploads.at(-1)?.raw).toEqual(edited);
    const patch = harness.server.requests.find(
      (request) =>
        request.method === "PATCH" && request.pathname === `/items/${fileId}`,
    );
    expect(
      (JSON.parse(patch?.body ?? "{}") as { properties?: unknown }).properties,
      "the update did not name the new bytes, so the item still names the old file",
    ).toMatchObject({ blob_ref: hashOf(edited) });

    const uploadsBefore = harness.server.requests.filter(
      (request) => request.pathname === "/blobs",
    ).length;
    renameSync(join(harness.dir, "photo.png"), join(harness.dir, "moved.png"));
    const moved = await harness.folder.push();
    expect(moved.ok).toBe(true);
    if (!moved.ok) return;
    expect(moved.value.scan.renamed).toBe(1);
    const rename = harness.server.requests
      .filter(
        (request) =>
          request.method === "PATCH" && request.pathname === `/items/${fileId}`,
      )
      .at(-1);
    const renamed = JSON.parse(rename?.body ?? "{}") as Record<string, unknown>;
    expect(
      renamed,
      "the move did not carry the title the folder gave the file",
    ).toMatchObject({ properties: { title: "moved.png" } });
    expect(renamed).not.toHaveProperty("source_id");
    expect(
      harness.server.requests.filter((request) => request.pathname === "/blobs")
        .length,
      "a move alone sent the unchanged bytes again",
    ).toBe(uploadsBefore);
  });

  it("writes a file item's bytes as its file, and reports them absent where it cannot fetch them", async () => {
    const bytes = photo;
    const hash = hashOf(bytes);
    const other = Buffer.from("the bytes another file item names\n");
    harness = await folderHarness("folder-file-pull", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000f1",
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hash,
                mime_type: "image/png",
              },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000f2",
              type: "core.file",
              properties: {
                title: "broken.txt",
                blob_ref: hashOf(other),
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, bytes);
    scriptBlob(harness.server, other, Buffer.from("not those bytes\n"));

    await harness.server.offline();
    const offline = await harness.folder.pull();
    expect(
      offline.ok,
      `a pull that could not fetch one file's bytes failed as a whole: ${JSON.stringify(offline)}`,
    ).toBe(true);
    if (!offline.ok) return;
    expect(
      offline.value.absent,
      "a file item whose bytes could not be had was not reported",
    ).toBe(2);
    expect(
      offline.value.flagged
        .filter((file) => file.flag === "absent")
        .map((file) => [file.item, file.path])
        .sort(),
      "the pull counted a file item whose bytes it could not have without naming it",
    ).toEqual([
      ["01a00000-0000-7000-8000-0000000000f1", "photo.png"],
      ["01a00000-0000-7000-8000-0000000000f2", "broken.txt"],
    ]);
    expect(
      existsSync(join(harness.dir, "photo.png")),
      "the pull wrote a file for bytes it does not have",
    ).toBe(false);

    // The witness: the same pull with the server back writes the bytes, so
    // the absence above was the bytes and not a pull that writes no files.
    await harness.server.online();
    const pulled = await harness.folder.pull();
    expect(
      pulled.ok,
      `one file whose bytes could not be written failed the whole pull: ${JSON.stringify(pulled)}`,
    ).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.written).toBe(1);
    expect(pulled.value.absent).toBe(1);
    expect(readFileSync(join(harness.dir, "photo.png"))).toEqual(bytes);
    expect(existsSync(join(harness.dir, "broken.txt"))).toBe(false);

    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.unchanged,
      "the file the pull wrote was read back as a change to push",
    ).toBe(1);
    expect(scanned.value.created + scanned.value.updated).toBe(0);

    await harness.server.offline();
    const again = await harness.folder.pull();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(
      again.value.unchanged,
      "a file already on the disk was fetched again, and reported absent with the server away",
    ).toBe(1);
    await harness.server.online();
  });

  it("keeps no copy beside the store of bytes its file holds, and fetches them again when asked", async () => {
    const hash = hashOf(photo);
    harness = await folderHarness("folder-file-let-go", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000f6",
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hash,
                mime_type: "image/png",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, photo);
    const fetched = (): number =>
      harness!.server.requests.filter((request) =>
        request.pathname.startsWith("/links/"),
      ).length;

    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(readFileSync(join(harness.dir, "photo.png"))).toEqual(photo);
    // The witness: the bytes came through the copy beside the store, so its
    // absence below is the pull letting them go.
    expect(fetched(), "the pull wrote the file without fetching it").toBe(1);
    const device = harness.folder.device();
    const copy = `${device.store}.blobs/${hash.slice("sha256:".length)}`;
    expect(
      existsSync(copy),
      "the folder kept a second copy of bytes its file already holds, so every file it pulls takes twice its size on the disk",
    ).toBe(false);

    const asked = await device.blob(hash);
    expect(asked.ok, JSON.stringify(asked)).toBe(true);
    if (!asked.ok) return;
    expect(readFileSync(asked.value.path)).toEqual(photo);
    expect(fetched(), "bytes let go were answered without a fetch").toBe(2);
  });

  it("ends a pull whose credential is refused, rather than counting each file absent", async () => {
    const hash = hashOf(photo);
    harness = await folderHarness("folder-file-credential", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000f3",
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hash,
                mime_type: "image/png",
              },
            },
          },
        ],
      },
    });
    harness.server.copyAnswer(
      "GET",
      `/blobs/${hash}/url`,
      refusal(401, "unauthorized", "no credential"),
    );
    const refused = await harness.folder.pull();
    expect(
      refused.ok,
      "a refused credential was counted as one absent file, and every other file would be too",
    ).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("unauthorized");
  });

  it("writes an item carrying a blob_ref outside the file types as a document", async () => {
    const unfetched = hashOf(Buffer.from("not fetched"));
    const bytes = Buffer.from("the bytes a file item names\n");
    harness = await folderHarness("folder-file-not-a-file", {
      settings: {
        query: { types: ["core.note", "core.bookmark", "core.file"] },
        defaults: { type: "core.note" },
      },
      items: {
        "core.bookmark": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000b1",
              type: "core.bookmark",
              properties: { title: "Budget.xlsx", blob_ref: unfetched },
            },
          },
        ],
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000b2",
              type: "core.file",
              properties: {
                title: "notes.txt",
                blob_ref: hashOf(bytes),
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, bytes);
    const pulled = await harness.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.written).toBe(2);
    expect(
      existsSync(join(harness.dir, "Budget.xlsx.md")),
      "an item of a type that is not a file was written under a file's name, so the next scan would not read it as the document it is",
    ).toBe(true);
    const fetched = (hash: string) =>
      harness!.server.requests.some((request) =>
        request.pathname.startsWith(`/blobs/${hash}`),
      );
    // The witness: the same pull fetched the file item's bytes.
    expect(
      fetched(hashOf(bytes)),
      "the pull fetched no bytes at all, so nothing here is about the bookmark",
    ).toBe(true);
    expect(readFileSync(join(harness.dir, "notes.txt"))).toEqual(bytes);
    expect(
      fetched(unfetched),
      "the pull fetched bytes for an item that is not a file",
    ).toBe(false);
  });

  it("keeps a title somebody set when the file moves", async () => {
    const id = "01a00000-0000-7000-8000-0000000000f4";
    const row = {
      id,
      type: "core.file.image",
      properties: {
        title: "photo.png",
        blob_ref: hashOf(photo),
        mime_type: "image/png",
      },
    };
    harness = await folderHarness("folder-file-titled", {
      settings,
      items: { "core.file": [{ item: row }] },
      events: [
        copyReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              ...row,
              version: 2,
              properties: { ...row.properties, title: "Holiday" },
            }),
          ),
        ]),
      ],
    });
    scriptBlob(harness.server, photo);
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    expect((await harness.folder.pull()).ok).toBe(true);
    const caught = await harness.folder.device().catchUp();
    expect(caught.ok ? caught.value.applied : 0).toBe(1);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(harness.dir, "photo.png"))).toEqual(photo);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(edges.placements(harness.settings.id).get(id)).toBe("photo.png");
    renameSync(join(harness.dir, "photo.png"), join(harness.dir, "moved.png"));
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the move was followed.
    expect(pushed.value.scan.renamed).toBe(1);
    expect(
      sentUpdates(harness),
      "a move wrote the file's name over a title somebody gave the item",
    ).toEqual([]);
    expect(
      edges.placements(harness.settings.id).get(id),
      "a file item's move did not move its placement",
    ).toBe("moved.png");
  });

  const receipt = Buffer.from("%PDF-1.4\nboiler receipt\n");
  const fileRow = (
    id: string,
    title: string,
    mime: string,
    bytes: Buffer = receipt,
  ) => ({
    id,
    type: "core.file",
    properties: { title, blob_ref: hashOf(bytes), mime_type: mime },
  });

  it("names a file item's file with the extension its type needs where its title has none", async () => {
    const rows = [
      fileRow(
        "01a00000-0000-7000-8000-0000000000e1",
        "Boiler receipt",
        "application/pdf",
      ),
      fileRow(
        "01a00000-0000-7000-8000-0000000000e2",
        "Boiler receipt",
        "application/pdf",
      ),
      fileRow(
        "01a00000-0000-7000-8000-0000000000e3",
        "Receipt.pdf",
        "application/pdf",
      ),
      fileRow("01a00000-0000-7000-8000-0000000000ea", "Notes", "text/markdown"),
      fileRow(
        "01a00000-0000-7000-8000-0000000000e5",
        "Blob",
        "application/octet-stream",
      ),
    ];
    harness = await folderHarness("folder-file-extension", {
      settings,
      items: { "core.file": rows.map((item) => ({ item })) },
    });
    scriptBlob(harness.server, receipt);
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });

    expect((await harness.folder.pull()).ok).toBe(true);
    const names = readdirSync(harness.dir)
      .filter((name) => !name.startsWith("."))
      .sort();
    expect(
      names,
      "a file item's file was named without the extension its type needs, or two items of one title shared a name",
    ).toEqual([
      "Blob",
      "Boiler receipt (2).pdf",
      "Boiler receipt.pdf",
      "Notes",
      "Receipt.pdf",
    ]);
    for (const name of names)
      expect(readFileSync(join(harness.dir, name))).toEqual(receipt);

    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness)).toEqual([]);
    expect(sentCreates(harness)).toEqual([]);
    const placed = edges.placements(harness.settings.id);
    expect(
      rows.map((row) => placed.get(row.id)).sort(),
      "a placement did not name the file written",
    ).toEqual(names.slice().sort());
  });

  it("names a file item's file the same on every computer, with the extension its type needs", async () => {
    const id = "01a00000-0000-7000-8000-0000000000e6";
    const row = fileRow(id, "Boiler receipt", "application/pdf");
    harness = await folderHarness("folder-file-extension-a", {
      settings,
      items: { "core.file": [{ item: row }] },
    });
    scriptBlob(harness.server, receipt);
    scriptFolderWrites(harness, { edges: new EdgeDoor() });
    second = await folderHarness("folder-file-extension-b", {
      settings,
      items: { "core.file": [{ item: row }] },
    });
    scriptBlob(second.server, receipt);
    scriptFolderWrites(second, { edges: new EdgeDoor() });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await second.folder.pull()).ok).toBe(true);
    expect(
      readdirSync(harness.dir).filter((name) => !name.startsWith(".")),
    ).toEqual(["Boiler receipt.pdf"]);
    expect(
      readdirSync(second.dir).filter((name) => !name.startsWith(".")),
    ).toEqual(["Boiler receipt.pdf"]);
  });

  it("sends a renamed file item's new name as its title, with the extension only where the person typed one", async () => {
    const ids = [
      "01a00000-0000-7000-8000-0000000000e7",
      "01a00000-0000-7000-8000-0000000000e8",
      "01a00000-0000-7000-8000-0000000000e9",
    ];
    harness = await folderHarness("folder-file-extension-rename", {
      settings,
      items: {
        "core.file": [
          { item: fileRow(ids[0], "Boiler receipt", "application/pdf") },
          { item: fileRow(ids[1], "Warranty", "application/pdf") },
          { item: fileRow(ids[2], "Manual", "application/pdf") },
        ],
      },
    });
    scriptBlob(harness.server, receipt);
    scriptFolderWrites(harness, { edges: new EdgeDoor() });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness)).toEqual([]);

    renameSync(
      join(harness.dir, "Boiler receipt.pdf"),
      join(harness.dir, "Receipt 2.pdf"),
    );
    renameSync(
      join(harness.dir, "Warranty.pdf"),
      join(harness.dir, "Warranty copy"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.renamed).toBe(2);
    const titles = new Map(
      sentUpdates(harness).map((sent) => [
        sent.id,
        (sent.body.properties as Record<string, unknown> | undefined)?.title,
      ]),
    );
    expect(
      titles.get(ids[0]),
      "a rename to a name with an extension did not become the title",
    ).toBe("Receipt 2.pdf");
    expect(
      titles.get(ids[1]),
      "a rename to a name with no extension gained the extension the file had",
    ).toBe("Warranty copy");
    expect(titles.has(ids[2]), "a file nobody renamed was retitled").toBe(
      false,
    );
  });

  it("keeps the name of a file an older build wrote with no extension", async () => {
    const id = "01a00000-0000-7000-8000-0000000000eb";
    const row = fileRow(id, "Boiler receipt", "application/pdf");
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-file-extension-older", {
      settings,
      items: { "core.file": [{ item: row }] },
      hydrate: false,
      events: [edges.stream()],
    });
    const edge: WireEdgeOptions = {
      id: randomUUID(),
      from_id: id,
      to_id: harness.settings.id,
      edge_type: "in-folder",
      properties: { path: "Boiler receipt" },
    };
    edges.hold(edge);
    (row as WireItemOptions).edges = {
      "in-folder": {
        data: [wireEdge(edges.edges.get(edge.id)!)],
        next_cursor: null,
      },
    };
    scriptBlob(harness.server, receipt);
    scriptFolderWrites(harness, { edges });
    expect((await harness.folder.hydrate()).ok).toBe(true);
    writeFileSync(join(harness.dir, "Boiler receipt"), receipt);

    for (let round = 0; round < 2; round += 1) {
      expect((await harness.folder.pull()).ok).toBe(true);
      expect((await harness.folder.push()).ok).toBe(true);
    }
    expect(
      readdirSync(harness.dir).filter((name) => !name.startsWith(".")),
      "a file an older build named with no extension was renamed",
    ).toEqual(["Boiler receipt"]);
    expect(readFileSync(join(harness.dir, "Boiler receipt"))).toEqual(receipt);
    expect(
      edges.placements(harness.settings.id).get(id),
      "the placement of an existing file changed",
    ).toBe("Boiler receipt");
    expect(sentUpdates(harness), "an existing file was retitled").toEqual([]);
    expect(sentCreates(harness), "an existing file was created again").toEqual(
      [],
    );
  });

  it("keeps the file of an item whose new bytes cannot be had", async () => {
    const hash = hashOf(photo);
    const later = Buffer.concat([photo, Buffer.from("later")]);
    const row = {
      id: "01a00000-0000-7000-8000-0000000000f5",
      type: "core.file.image",
      properties: {
        title: "photo.png",
        blob_ref: hash,
        mime_type: "image/png",
      },
    };
    harness = await folderHarness("folder-file-kept", {
      settings,
      items: { "core.file": [{ item: row }] },
      events: [
        copyReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              ...row,
              version: 2,
              properties: { ...row.properties, blob_ref: hashOf(later) },
            }),
          ),
        ]),
      ],
    });
    scriptBlob(harness.server, photo);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);

    await harness.server.offline();
    const pulled = await harness.folder.pull();
    await harness.server.online();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.absent).toBe(1);
    expect(
      readFileSync(join(harness.dir, "photo.png")),
      "the file of an item still held was taken away because its new bytes could not be fetched",
    ).toEqual(photo);
  });

  it("counts absent the bytes a failing server, a rate limit or an unreadable held copy cannot give", async () => {
    const image = (id: string, title: string, bytes: Buffer) => ({
      item: {
        id,
        type: "core.file.image",
        properties: { title, blob_ref: hashOf(bytes), mime_type: "image/png" },
      },
    });
    const [failing, limited, held] = [2, 3, 4].map((last) =>
      Buffer.concat([photo, Buffer.from([last])]),
    ) as [Buffer, Buffer, Buffer];
    harness = await folderHarness("folder-file-absent", {
      settings,
      items: {
        "core.file": [
          image("01a00000-0000-7000-8000-0000000000fa", "failing.png", failing),
          image("01a00000-0000-7000-8000-0000000000fb", "limited.png", limited),
          image("01a00000-0000-7000-8000-0000000000fc", "held.png", held),
        ],
      },
    });
    // Each refusal stands while the command tries again.
    let refusing = true;
    for (const [bytes, answer] of [
      [failing, refusal(503, "service_unavailable", "try again")],
      [limited, answers.rateLimited(1)],
    ] as const) {
      scriptBlob(harness.server, bytes, bytes, () =>
        refusing ? answer : undefined,
      );
    }
    const blobs = join(harness.dir, ".marfa", "core.sqlite.blobs");
    mkdirSync(blobs, { recursive: true });
    const copy = join(blobs, hashOf(held).slice("sha256:".length));
    writeFileSync(copy, held);
    chmodSync(copy, 0o000);
    try {
      const pulled = await harness.folder.pullWithExit();
      expect(
        pulled.ok,
        `a file whose bytes could not be had ended the pull: ${JSON.stringify(pulled)}`,
      ).toBe(true);
      if (!pulled.ok) return;
      expect(pulled.value.absent).toBe(3);
      expect(pulled.value.written).toBe(0);
      expect(pulled.value.exit).toBe(3);
    } finally {
      chmodSync(copy, 0o600);
    }
    refusing = false;
    // The witness: with the server answering and the copy readable, each is
    // written.
    const again = await harness.folder.pull();
    expect(again.ok && [again.value.absent, again.value.written]).toEqual([
      0, 3,
    ]);
    expect(readFileSync(join(harness.dir, "held.png"))).toEqual(held);
  });

  it("asks for no more files' bytes once a rate limit refuses one, and says how long the server asks for", async () => {
    const images = [5, 6, 7, 8].map((last) =>
      Buffer.concat([photo, Buffer.from([last])]),
    );
    harness = await folderHarness("folder-pull-limited", {
      settings,
      items: {
        "core.file": images.map((bytes, at) => ({
          item: {
            id: `01a00000-0000-7000-8000-0000000001a${String(at)}`,
            type: "core.file.image",
            properties: {
              title: `image ${String(at)}.png`,
              blob_ref: hashOf(bytes),
              mime_type: "image/png",
            },
          },
        })),
      },
    });
    const asked = () =>
      harness!.server.requests.filter((request) =>
        /^\/blobs\/[^/]+\/url$/.test(request.pathname),
      ).length;
    let limiting = true;
    for (const bytes of images) {
      scriptBlob(harness.server, bytes, bytes, () =>
        limiting ? answers.rateLimited(1) : undefined,
      );
    }

    const pulled = await harness.folder.pullWithExit();

    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    // One in each of the three pulls the command made before it gave up.
    expect(asked()).toBe(3);
    expect(pulled.value).toMatchObject({
      absent: 4,
      written: 0,
      exit: 3,
      limited: { retry_after_seconds: 1 },
    });

    // The witness: with no limit, one pull asks for the bytes of all four.
    limiting = false;
    const again = await harness.folder.pullWithExit();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(asked()).toBe(7);
    expect(again.value).toMatchObject({ absent: 0, written: 4, exit: 0 });
    expect(again.value.limited).toBeUndefined();
  });

  it("fetches the rest of a watch's files once the wait a rate limit named is over, without waiting for a change", async () => {
    const images = [9, 10].map((last) =>
      Buffer.concat([photo, Buffer.from([last])]),
    );
    harness = await folderHarness("folder-watch-pull-limited", {
      settings,
      items: {
        "core.file": images.map((bytes, at) => ({
          item: {
            id: `01a00000-0000-7000-8000-0000000001b${String(at)}`,
            type: "core.file.image",
            properties: {
              title: `image ${String(at)}.png`,
              blob_ref: hashOf(bytes),
              mime_type: "image/png",
            },
          },
        })),
      },
    });
    scriptFolderWrites(harness);
    // A monotonic clock, so an adjustment of the wall clock cannot move the gap this measures.
    const asked: number[] = [];
    for (const bytes of images) {
      scriptBlob(harness.server, bytes, bytes, () => {
        asked.push(performance.now());
        return asked.length === 1 ? answers.rateLimited() : undefined;
      });
    }
    const watching = harness.folder.watchText();
    try {
      // The bound is generous so a loaded machine meets it, and far below the ten minutes between a watch's full passes.
      await vi.waitFor(
        () => {
          for (const at of images.keys()) {
            expect(
              existsSync(join(harness!.dir, `image ${String(at)}.png`)),
              watching.stdout,
            ).toBe(true);
          }
        },
        { timeout: 60_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(asked).toHaveLength(3);
    expect(
      asked[1]! - asked[0]!,
      "the watch asked again before the wait the rate limit named",
    ).toBeGreaterThanOrEqual(1900);
    expect(watching.stdout).toContain(
      "the server is limiting requests; waiting 2s",
    );
  });

  it("holds a file's move behind an edit of its bytes that waits on their upload", async () => {
    const id = "01a00000-0000-7000-8000-0000000000f7";
    const text = Buffer.from("plain text a server holds as a file\n");
    harness = await folderHarness("folder-file-move-behind-bytes", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id,
              type: "core.file",
              properties: {
                title: "notes.txt",
                blob_ref: hashOf(text),
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, text);
    const rows = scriptFolderWrites(harness);
    harness.server.answer("POST", "/blobs", answers.serverFault());
    acceptUploads(harness.server);
    expect((await harness.folder.pull()).ok).toBe(true);

    const edited = Buffer.from("plain text, edited\n");
    writeFileSync(join(harness.dir, "notes.txt"), edited);
    expect((await harness.folder.scan()).ok).toBe(true);
    renameSync(join(harness.dir, "notes.txt"), join(harness.dir, "moved.txt"));
    expect((await harness.folder.scan()).ok).toBe(true);

    expect((await harness.folder.push()).ok).toBe(true);
    const held = await harness.folder.device().queue();
    expect(held.ok).toBe(true);
    if (!held.ok) return;
    expect(
      held.value
        .filter((row) => row.kind === "update_item")
        .map((row) => [row.verdict, row.reason]),
      "the move went out ahead of the edit of the bytes, which was waiting on their upload",
    ).toEqual([
      ["blocked", "awaiting_dependency"],
      ["blocked", "awaiting_dependency"],
    ]);

    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      harness.server.requests
        .filter(
          (request) =>
            request.method === "PATCH" && request.pathname === `/items/${id}`,
        )
        .map(
          (request) =>
            (JSON.parse(request.body) as { version?: unknown }).version,
        ),
    ).toEqual([1, 2]);
    expect([
      rows.get(id)?.properties.title,
      rows.get(id)?.properties.blob_ref,
    ]).toEqual(["moved.txt", hashOf(edited)]);
  });

  it("holds a file's second move behind its first, which had no answer, though the bytes between them are refused", async () => {
    const id = "01a00000-0000-7000-8000-0000000000f8";
    const text = Buffer.from("plain text a server holds as a file\n");
    harness = await folderHarness("folder-move-behind-refused-bytes", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id,
              type: "core.file",
              properties: {
                title: "notes.txt",
                blob_ref: hashOf(text),
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, text);
    harness.server.answer("PATCH", /^\/items\/[^/]+$/, answers.serverFault());
    const rows = scriptFolderWrites(harness);
    harness.server.answer(
      "POST",
      "/blobs",
      refusal(400, "validation_error", "not bytes this server takes"),
    );
    expect((await harness.folder.pull()).ok).toBe(true);

    renameSync(join(harness.dir, "notes.txt"), join(harness.dir, "first.txt"));
    expect((await harness.folder.scan()).ok).toBe(true);
    writeFileSync(join(harness.dir, "first.txt"), "plain text, edited\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    renameSync(join(harness.dir, "first.txt"), join(harness.dir, "second.txt"));
    expect((await harness.folder.scan()).ok).toBe(true);

    const device = harness.folder.device();
    expect((await device.drain()).ok).toBe(true);
    const patches = (): unknown[] =>
      harness?.server.requests
        .filter(
          (request) =>
            request.method === "PATCH" && request.pathname === `/items/${id}`,
        )
        .map(
          (request) =>
            (JSON.parse(request.body) as { version?: unknown }).version,
        ) ?? [];
    const edits = async () => {
      const queued = await device.queue();
      expect(queued.ok).toBe(true);
      return queued.ok
        ? queued.value
            .filter((row) => row.kind === "update_item")
            .map((row) => [row.verdict, row.reason])
        : [];
    };
    expect(
      await edits(),
      "the second move went out beside the first, which had no answer, because the edit of the bytes between them was refused and stepped out of line",
    ).toEqual([
      [null, null],
      ["blocked", "awaiting_dependency"],
      ["blocked", "awaiting_dependency"],
    ]);
    expect(patches()).toEqual([1]);

    expect((await device.drain()).ok).toBe(true);
    expect((await edits()).map(([verdict]) => verdict)).toEqual([
      "accepted",
      "refused",
      "accepted",
    ]);
    expect(patches()).toEqual([1, 1, 2]);
    expect(rows.get(id)?.properties.title).toBe("second.txt");
  });

  it("holds a file's move behind an edit of its bytes that cannot be opened for now", async () => {
    const id = "01a00000-0000-7000-8000-0000000000f9";
    const text = Buffer.from("plain text a server holds as a file\n");
    harness = await folderHarness("folder-file-move-behind-locked-bytes", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id,
              type: "core.file",
              properties: {
                title: "notes.txt",
                blob_ref: hashOf(text),
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, text);
    const rows = scriptFolderWrites(harness);
    acceptUploads(harness.server);
    expect((await harness.folder.pull()).ok).toBe(true);

    const edited = Buffer.from("plain text, edited and locked\n");
    writeFileSync(join(harness.dir, "notes.txt"), edited);
    expect((await harness.folder.scan()).ok).toBe(true);
    renameSync(join(harness.dir, "notes.txt"), join(harness.dir, "moved.txt"));
    expect((await harness.folder.scan()).ok).toBe(true);

    const device = harness.folder.device();
    const heldAt = `${device.store}.blobs/${hashOf(edited).slice("sha256:".length)}`;
    chmodSync(heldAt, 0o000);
    try {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok) return;
      const held = await device.queue();
      expect(held.ok).toBe(true);
      if (!held.ok) return;
      // The witness: the upload was tried, met bytes it could not open, and
      // was left unanswered.
      expect(
        drained.value.verdicts.find((row) => row.kind === "upload_blob")
          ?.reason ?? "",
        "the upload was never tried, so nothing here waited on bytes that could not be opened",
      ).toContain(`the bytes of ${hashOf(edited)} could not be opened`);
      expect(
        held.value.find((row) => row.kind === "upload_blob")?.verdict,
      ).toBe(null);
      expect(
        held.value
          .filter((row) => row.kind === "update_item")
          .map((row) => [row.verdict, row.reason]),
        "the move went out ahead of the edit of the bytes, which waits on bytes that could not be opened",
      ).toEqual([
        ["blocked", "awaiting_dependency"],
        ["blocked", "awaiting_dependency"],
      ]);
    } finally {
      chmodSync(heldAt, 0o644);
    }

    expect((await device.drain()).ok).toBe(true);
    expect([
      rows.get(id)?.properties.title,
      rows.get(id)?.properties.blob_ref,
    ]).toEqual(["moved.txt", hashOf(edited)]);
  });

  it("sends an edited file item named like a document as bytes", async () => {
    const text = Buffer.from("plain text a server holds as a file\n");
    const hash = hashOf(text);
    harness = await folderHarness("folder-file-text", {
      settings,
      items: {
        "core.file": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000f6",
              type: "core.file",
              properties: {
                title: "notes.txt",
                blob_ref: hash,
                mime_type: "text/plain",
              },
            },
          },
        ],
      },
    });
    scriptBlob(harness.server, text);
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(harness.dir, "notes.txt"))).toEqual(text);

    const edited = Buffer.from("plain text, edited\n");
    writeFileSync(join(harness.dir, "notes.txt"), edited);
    expect((await harness.folder.push()).ok).toBe(true);
    const upload = harness.server.requests.find(
      (request) => request.pathname === "/blobs",
    );
    expect(
      upload?.raw,
      "an edited file item named like a document was not sent as bytes",
    ).toEqual(edited);
    const patch = JSON.parse(
      harness.server.requests.find((request) => request.method === "PATCH")
        ?.body ?? "{}",
    ) as { properties?: Record<string, unknown> };
    expect(patch.properties).toMatchObject({ blob_ref: hashOf(edited) });
    expect(
      patch.properties?.body,
      "the file's text was sent as a document's body",
    ).toBeUndefined();
  });

  it.each(DOC_NAMES)(
    "sends a file item pulled to a document name as its bytes, whatever they hold, named %s",
    async (name) => {
      const itemId = "01a00000-0000-7000-8000-0000000000f7";
      const noteId = "01a00000-0000-7000-8000-0000000000f8";
      const text = Buffer.from("plain text a server holds as a file\n");
      harness = await folderHarness("folder-file-at-document-name", {
        settings,
        items: {
          "core.file": [
            {
              item: {
                id: itemId,
                type: "core.file",
                properties: {
                  title: name,
                  blob_ref: hashOf(text),
                  mime_type: name.toLowerCase().endsWith(".txt")
                    ? "text/plain"
                    : "text/markdown",
                },
              },
            },
          ],
          "core.note": [
            {
              item: {
                id: noteId,
                properties: { title: "Witness", body: "as it was\n" },
              },
            },
          ],
        },
      });
      scriptBlob(harness.server, text);
      scriptFolderWrites(harness);
      acceptUploads(harness.server);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(readFileSync(join(harness.dir, name))).toEqual(text);

      const made = harness;
      const uploads = () =>
        made.server.requests
          .filter((request) => request.pathname === "/blobs")
          .map((request) => request.raw);
      const bytesSentFor = (id: string) =>
        sentUpdates(made)
          .filter((sent) => sent.id === id)
          .map((sent) => sent.body);

      const cases: Array<[string, Buffer, string]> = [
        // Valid UTF-8 that does not parse as frontmatter.
        [
          "frontmatter that does not parse",
          Buffer.from("---\ntitle: [x\n---\n"),
          "unreadable",
        ],
        // Latin-1, which is no UTF-8: an accent is one byte, 0xE9.
        [
          "bytes that are not UTF-8",
          Buffer.from("caf\xe9\n", "latin1"),
          "encoding",
        ],
        // UTF-16 with no byte-order mark: each letter beside a NUL.
        ["bytes that hold NUL", Buffer.from("wide\n", "utf16le"), "encoding"],
      ];
      for (const [label, edited, flag] of cases) {
        const sent = bytesSentFor(itemId).length;
        const held = bytesSentFor(noteId).length;
        writeFileSync(join(harness.dir, name), edited);
        // The witness: a note holding the same bytes is held, not sent.
        writeFileSync(join(harness.dir, "Witness.md"), edited);
        const pushed = await harness.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        if (!pushed.ok) return;
        expect(
          pushed.value.scan.flagged.map((file) => [file.path, file.flag]),
          `${label}: the file item was held, or the note was not`,
        ).toEqual([["Witness.md", flag]]);
        expect(
          uploads().some((raw) => raw.equals(edited)),
          `${label}: the file item's bytes were not uploaded`,
        ).toBe(true);
        const patches = bytesSentFor(itemId).slice(sent);
        expect(patches, label).toHaveLength(1);
        expect(
          (patches[0]?.properties as Record<string, unknown>).blob_ref,
          label,
        ).toBe(hashOf(edited));
        expect(
          (patches[0]?.properties as Record<string, unknown>).body,
          `${label}: the file's text was sent as a document's body`,
        ).toBeUndefined();
        expect(
          bytesSentFor(noteId).slice(held),
          `${label}: the note was sent`,
        ).toEqual([]);
        expect(readFileSync(join(harness.dir, name))).toEqual(edited);
      }
    },
  );

  async function pulledFileItem(
    label: string,
    id: string,
    title: string,
    bytes: Buffer,
    options: {
      type?: string;
      mime?: string;
      settings?: FolderSettings;
      catalog?: Responder;
    } = {},
  ): Promise<FolderHarness> {
    const made = await folderHarness(label, {
      settings: options.settings ?? settings,
      catalog: options.catalog,
      items: {
        [options.type ?? "core.file"]: [
          {
            item: {
              id,
              type: options.type ?? "core.file",
              properties: {
                title,
                blob_ref: hashOf(bytes),
                mime_type: options.mime ?? "application/octet-stream",
              },
            },
          },
        ],
      },
    });
    harness = made;
    scriptBlob(made.server, bytes);
    scriptFolderWrites(made);
    acceptUploads(made.server);
    expect((await made.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(made.dir, title))).toEqual(bytes);
    return made;
  }

  it.each(DOC_NAMES)(
    "waits for a file item emptied at a document name, and still sends the rest, named %s",
    async (name) => {
      const id = "01a00000-0000-7000-8000-0000000000fa";
      const original = Buffer.from("bytes a server holds as a file\n");
      const made = await pulledFileItem(
        "folder-file-emptied",
        id,
        "archive.bin",
        original,
      );
      renameSync(join(made.dir, "archive.bin"), join(made.dir, name));
      expect((await made.folder.push()).ok).toBe(true);

      // An editor empties the file before it writes. The witness: a new file in the same scan is sent.
      const sent = sentUpdates(made).length;
      writeFileSync(join(made.dir, name), Buffer.alloc(0));
      writeFileSync(join(made.dir, "witness.bin"), Buffer.from([7, 7, 5]));
      const emptied = await made.folder.push();
      expect(
        emptied.ok,
        `an emptied file item failed the scan: ${JSON.stringify(emptied)}`,
      ).toBe(true);
      if (!emptied.ok) return;
      expect(emptied.value.scan.flagged).toEqual([]);
      expect(sentTitles(made)).toContain("witness.bin");
      expect(
        sentUpdates(made)
          .slice(sent)
          .filter((one) => one.id === id),
        "an empty file was sent as the item's bytes",
      ).toEqual([]);
      expect(
        made.server.requests.filter(
          (request) =>
            request.pathname === "/blobs" && request.raw.length === 0,
        ),
      ).toEqual([]);

      const edited = Buffer.from("written whole\n");
      writeFileSync(join(made.dir, name), edited);
      expect((await made.folder.push()).ok).toBe(true);
      expect(
        sentUpdates(made)
          .filter((one) => one.id === id)
          .map(
            (one) => (one.body.properties as Record<string, unknown>).blob_ref,
          ),
      ).toContain(hashOf(edited));
    },
  );

  it("reads a new note written where a moved file item was as a note", async () => {
    const id = "01a00000-0000-7000-8000-0000000000fd";
    const made = await pulledFileItem(
      "folder-file-moved-note-after",
      id,
      "capture.bin",
      Buffer.from("initial file bytes"),
      { settings: { query: { types: ["core.note", "core.file"] } } },
    );
    renameSync(join(made.dir, "capture.bin"), join(made.dir, "notes.md"));
    expect((await made.folder.push()).ok).toBe(true);

    renameSync(join(made.dir, "notes.md"), join(made.dir, "moved.md"));
    writeFileSync(
      join(made.dir, "notes.md"),
      "---\ntitle: Fresh\ntags: [kept]\n---\nthe body\n![[y.pdf]]\n",
    );
    writeFileSync(join(made.dir, "y.pdf"), photo);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);

    const note = sentCreates(made).find(
      (sent) => (sent.properties as Record<string, unknown>).title === "Fresh",
    );
    expect(note, "the new note was not created").toBeDefined();
    expect(
      (note?.properties as Record<string, unknown>).body,
      "the new note was created without its body",
    ).toBe("the body\n![[y.pdf]]\n");
    // The witness for the embed: it goes up with the note that names it.
    expect(sentTitles(made), "the note's embed was not followed").toContain(
      "y.pdf",
    );
    expect(
      sentUpdates(made)
        .filter((sent) => sent.id === id)
        .map((sent) => (sent.body.properties as Record<string, unknown>).title),
      "the moved file item did not follow its file, or was sent as something else",
    ).toEqual(["notes.md", "moved.md"]);
    const text = readFileSync(join(made.dir, "notes.md"), "utf8");
    expect(text).toMatch(/^marfa_id: .+$/m);
    expect(text).toContain("tags: [kept]");
    expect(text).toContain("the body\n");
  });

  it("reports a file item at a document name by its item, not by its bytes", async () => {
    const id = "01a00000-0000-7000-8000-0000000000fe";
    // Latin-1, which is no UTF-8: an accent is one byte, 0xE9.
    const latin1 = Buffer.from("caf\xe9 archive\n", "latin1");
    // Control characters, each sent as six bytes in a document's JSON body:
    // past the size warning as text, and nothing as a file item's bytes.
    const large = Buffer.alloc(200_000, 1);
    const made = await pulledFileItem(
      "folder-file-doc-name-status",
      id,
      "archive.bin",
      latin1,
    );
    writeFileSync(join(made.dir, "large.bin"), large);
    expect((await made.folder.push()).ok).toBe(true);
    expect(sentTitles(made)).toContain("large.bin");
    renameSync(join(made.dir, "archive.bin"), join(made.dir, "notes.md"));
    renameSync(join(made.dir, "large.bin"), join(made.dir, "large.txt"));
    // The witnesses: new documents holding the same bytes are held, one for
    // its encoding and one for being past the request limit.
    writeFileSync(join(made.dir, "Witness.md"), latin1);
    writeFileSync(join(made.dir, "Large.md"), large);

    const status = await made.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    const of = (path: string) => {
      const file = status.value.files.find((one) => one.path === path);
      return [file?.status, file?.flag ?? null, file?.warning !== undefined];
    };
    expect(
      [of("notes.md"), of("large.txt")],
      "a file item at a document name was reported by its bytes",
    ).toEqual([
      ["waiting", null, false],
      ["waiting", null, false],
    ]);
    expect(of("Witness.md")).toEqual(["held", "encoding", false]);
    expect(
      of("Large.md").slice(0, 2),
      "a new document this size was not held",
    ).toEqual(["held", "refused"]);

    rmSync(join(made.dir, "Witness.md"));
    rmSync(join(made.dir, "Large.md"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.renamed).toBe(2);
    expect(pushed.value.scan.flagged).toEqual([]);
    expect(pushed.value.scan.warnings).toEqual([]);
  });

  it.each(DOC_NAMES)(
    "waits for a file item at a document name to stop changing, while every other file goes on, named %s",
    async (name) => {
      const id = "01a00000-0000-7000-8000-0000000000ff";
      const made = await pulledFileItem(
        "folder-file-doc-name-settle",
        id,
        "archive.bin",
        Buffer.from("bytes a server holds as a file\n"),
      );
      renameSync(join(made.dir, "archive.bin"), join(made.dir, name));
      expect((await made.folder.push()).ok).toBe(true);
      const uploads = () =>
        made.server.requests
          .filter(
            (request) =>
              request.method === "POST" && request.pathname === "/blobs",
          )
          .map((request) => request.raw);
      const before = uploads().length;

      const copying = join(made.dir, name);
      // Faster than the watch's debounce, for longer than it waits for the folder to settle, so passes run while the file is written.
      const writing = writeSteadily(copying, 50);
      await writing.started;
      const watching = made.folder.watch();
      let whole: Buffer;
      try {
        await new Promise((resolve) => setTimeout(resolve, 1_000));
        put(made, "other.md", "---\ntitle: Other\n---\nwritten beside it\n");
        // The witness: a pass ran, and sent a file, while the writing went on.
        await vi.waitFor(
          () => {
            expect(
              sentTitles(made),
              "no pass ran while the file was written, so nothing below shows a pass passing it over",
            ).toContain("Other");
          },
          { timeout: 30_000, interval: 100 },
        );
        await new Promise((resolve) => setTimeout(resolve, 6_000));
        await writing.stop();
        whole = readFileSync(copying);
        await vi.waitFor(
          () => {
            expect(
              sentUpdates(made)
                .filter((sent) => sent.id === id)
                .map(
                  (sent) =>
                    (sent.body.properties as Record<string, unknown>).blob_ref,
                ),
            ).toContain(hashOf(whole));
          },
          { timeout: 30_000, interval: 100 },
        );
        expect(watching.running(), watching.stderr).toBe(true);
      } finally {
        try {
          await writing.stop();
        } finally {
          await watching.stop();
        }
      }
      const sizes = uploads()
        .slice(before)
        .map((bytes) => bytes.length);
      expect(
        writing.neverSettled() ? sizes : sizes.slice(-1),
        `a file item at a document name was uploaded half-written (the writer's longest pause was ${String(writing.longestPause())} ms)`,
      ).toEqual([whole.length]);
    },
  );

  it.each(["notes.md", "Notes.TXT"])(
    "waits for a file item at a document name to stop changing however long the server takes to answer, named %s",
    async (name) => {
      const id = "01a00000-0000-7000-8000-000000000101";
      let slow = false;
      const made = await pulledFileItem(
        "folder-file-doc-name-slow-server",
        id,
        "archive.bin",
        Buffer.from("bytes a server holds as a file\n"),
        {
          // Longer than the watch's settle window, on the read a pass makes between reading a changed file and deciding whether to send it.
          catalog: (request) =>
            slow && request.pathname === "/types"
              ? {
                  kind: "gated",
                  until: new Promise((resolve) => setTimeout(resolve, 400)),
                  then: typeCatalog(),
                }
              : typeCatalog(),
        },
      );
      renameSync(join(made.dir, "archive.bin"), join(made.dir, name));
      expect((await made.folder.push()).ok).toBe(true);
      const uploads = () =>
        made.server.requests
          .filter(
            (request) =>
              request.method === "POST" && request.pathname === "/blobs",
          )
          .map((request) => request.raw);
      const before = uploads().length;

      slow = true;
      const copying = join(made.dir, name);
      const writing = writeSteadily(copying, 50);
      await writing.started;
      put(made, "other.md", "---\ntitle: Other\n---\nwritten beside it\n");
      const watching = made.folder.watch();
      let whole: Buffer;
      try {
        // The witness: a pass read both files, waited on the server and sent
        // this one, all while the writing went on.
        await vi.waitFor(
          () => {
            expect(
              sentTitles(made),
              "no pass ran while the file was written, so nothing below shows a pass passing it over",
            ).toContain("Other");
          },
          { timeout: 30_000, interval: 100 },
        );
        await writing.stop();
        whole = readFileSync(copying);
        await vi.waitFor(
          () => {
            expect(
              sentUpdates(made)
                .filter((sent) => sent.id === id)
                .map(
                  (sent) =>
                    (sent.body.properties as Record<string, unknown>).blob_ref,
                ),
            ).toContain(hashOf(whole));
          },
          { timeout: 30_000, interval: 100 },
        );
        expect(watching.running(), watching.stderr).toBe(true);
      } finally {
        try {
          await writing.stop();
        } finally {
          await watching.stop();
        }
      }
      const sizes = uploads()
        .slice(before)
        .map((bytes) => bytes.length);
      expect(
        writing.neverSettled() ? sizes : sizes.slice(-1),
        `a file item at a document name was uploaded half-written (the writer's longest pause was ${String(writing.longestPause())} ms)`,
      ).toEqual([whole.length]);
    },
  );

  it.each(DOC_NAMES)(
    "follows no embed in a file item's bytes at a document name, and still a note's, named %s",
    async (name) => {
      const id = "01a00000-0000-7000-8000-000000000100";
      const made = await pulledFileItem(
        "folder-file-doc-name-embeds",
        id,
        "archive.png",
        Buffer.from("![[x.bin]]\n"),
        {
          type: "core.file.image",
          mime: "image/png",
          settings: { query: { types: ["core.note", "core.file.image"] } },
        },
      );
      writeFileSync(join(made.dir, "x.bin"), Buffer.from([7, 7, 7]));
      renameSync(join(made.dir, "archive.png"), join(made.dir, name));
      // The witness: a note's embed in the same scan is followed.
      writeFileSync(join(made.dir, "note.md"), "a note\n![[y.bin]]\n");
      writeFileSync(join(made.dir, "y.bin"), Buffer.from([7, 7, 8]));
      const pushed = await made.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.scan.renamed).toBe(1);
      expect(pushed.value.scan.embeds).toEqual([]);
      expect(sentTitles(made), "the note's embed was not followed").toContain(
        "y.bin",
      );
      expect(
        sentTitles(made),
        "an embed in a file item's bytes was followed",
      ).not.toContain("x.bin");
    },
  );

  it.each([
    ["from a name that is no document", undefined],
    ["from a document name", "notes.md"],
    ["from a document name", "NOTES.MD"],
    ["from a document name", "Notes.Markdown"],
    ["from a document name", "Notes.TXT"],
  ])(
    "follows a file item moved %s to a name its query holds no type for",
    async (_label, via) => {
      const id = "01a00000-0000-7000-8000-000000000102";
      const made = await pulledFileItem(
        "folder-file-doc-name-moved-out",
        id,
        "archive.png",
        Buffer.from([0x89, 0x50, 0x4e, 0x47]),
        {
          type: "core.file.image",
          mime: "image/png",
          settings: { query: { types: ["core.note", "core.file.image"] } },
        },
      );
      let at = "archive.png";
      if (via !== undefined) {
        renameSync(join(made.dir, at), join(made.dir, via));
        expect((await made.folder.push()).ok).toBe(true);
        at = via;
      }
      const updates = sentUpdates(made).length;
      renameSync(join(made.dir, at), join(made.dir, "archive.bin"));
      const pushed = await made.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect([pushed.value.scan.renamed, pushed.value.scan.missing]).toEqual([
        1, 0,
      ]);
      expect(
        sentUpdates(made)
          .slice(updates)
          .filter((sent) => sent.id === id)
          .map(
            (sent) => (sent.body.properties as Record<string, unknown>).title,
          ),
        "the file item did not follow its file",
      ).toEqual(["archive.bin"]);
    },
  );

  it.each(MARKDOWN_NAMES)(
    "keeps a note whose file replaces a file item's at a document name, named %s",
    async (name) => {
      const id = "01a00000-0000-7000-8000-000000000101";
      const made = await pulledFileItem(
        "folder-file-doc-name-replaced",
        id,
        "archive.bin",
        Buffer.from([0x84, 0x84, 0x84, 0x84]),
      );
      writeFileSync(join(made.dir, "note.md"), "a note\n");
      expect((await made.folder.push()).ok).toBe(true);
      renameSync(join(made.dir, "archive.bin"), join(made.dir, name));
      expect((await made.folder.push()).ok).toBe(true);
      const note = readFileSync(join(made.dir, "note.md"));
      const noteId = /^marfa_id: (.+)$/m.exec(note.toString("utf8"))?.[1];
      expect(noteId, "the note's file names no id").toBeDefined();

      const updates = sentUpdates(made).length;
      const uploads = made.server.requests.length;
      writeFileSync(join(made.dir, "note.tmp"), note);
      renameSync(join(made.dir, "note.tmp"), join(made.dir, name));
      rmSync(join(made.dir, "note.md"));
      // A watch pass first, which waits for changing files that are not documents, then a plain scan.
      const watching = made.folder.watch();
      try {
        await vi.waitFor(
          () => {
            expect(
              sentUpdates(made)
                .slice(updates)
                .map((sent) => sent.id),
            ).toContain(noteId);
          },
          { timeout: 30_000, interval: 100 },
        );
      } finally {
        await watching.stop();
      }
      const pushed = await made.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.scan.missing).toBe(0);
      expect(pushed.value.scan.flagged).toEqual([]);
      expect(
        made.server.requests
          .slice(uploads)
          .filter((request) => request.pathname === "/blobs")
          .map((request) => request.raw),
        "the note's file was uploaded as the file item's bytes",
      ).toEqual([]);
      expect(
        sentUpdates(made)
          .slice(updates)
          .filter((sent) => sent.id === noteId)
          .map((sent) => (sent.body.properties as Record<string, unknown>).body)
          .filter((body) => body !== undefined),
        "the note lost its body",
      ).not.toContain("");
      expect(
        made.server.requests
          .slice(uploads)
          .filter(
            (request) =>
              request.method === "DELETE" &&
              request.pathname === `/items/${noteId}`,
          ),
        "the note was deleted",
      ).toEqual([]);
      const kept = readFileSync(join(made.dir, name), "utf8");
      expect(kept).toContain(`marfa_id: ${noteId}\n`);
      expect(kept).toMatch(/\na note\n$/);
    },
  );
});
