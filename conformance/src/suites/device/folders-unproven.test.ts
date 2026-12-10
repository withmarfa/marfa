import {
  existsSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { answers, refusal, wireEdge } from "../../device/marfa-answers.js";
import { folderHarness } from "./harness.js";
import type { FolderHarness } from "./harness.js";
import type { DoorItem, FolderDoor } from "../../device/folder-door.js";
import type { Answer, RecordedRequest } from "../../device/scripted-server.js";
import { withFault } from "../../utils/device-faults.js";
import {
  EdgeDoor,
  put,
  read,
  scriptFolderWrites,
  sentCreates,
  sentUpdates,
} from "./folders.shared.js";

let harness: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

const ID = "01a00000-0000-7000-8000-0000000c0001";

function note(version: number, body: string, tags: string[] = []): DoorItem {
  return {
    properties: { title: "Note", body },
    type: "core.note",
    source: "device-fixtures",
    source_id: null,
    version,
    tier: "library",
    tags,
  };
}

/** A folder over a directory another instance wrote: the item is at version 3 with "three", and its history holds 1 and 2. */
async function restored(
  label: string,
  file: string,
  options: {
    door?: (door: FolderDoor) => void;
    creating?: (answer: Answer, request: RecordedRequest) => Answer;
    refuseCopies?: boolean;
  } = {},
): Promise<Map<string, DoorItem>> {
  let held: Map<string, DoorItem> | undefined;
  if (options.refuseCopies === true) {
    options.creating = (answer, request) => {
      const sent = JSON.parse(request.body) as Record<string, unknown>;
      if (sent.conflicted_copy_of === undefined) return answer;
      // The door writes the copy before this answer replaces its own, so the copy is taken back out.
      held?.delete(String(sent.id));
      return refusal(403, "forbidden", "The fixture refuses the copy");
    };
  }
  harness = await folderHarness(label, {
    items: {
      "core.note": [
        {
          item: {
            id: ID,
            version: 3,
            properties: { title: "Note", body: "three\n" },
          },
        },
      ],
    },
  });
  const rows = scriptFolderWrites(harness, {
    door: (door) => {
      door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]);
      options.door?.(door);
    },
    ...(options.creating === undefined ? {} : { creating: options.creating }),
  });
  held = rows;
  put(harness, "Note.md", file);
  return rows;
}

function lined(version: number, body: string): string {
  return `---\nmarfa_id: ${ID}\nmarfa_version: ${version}\ntitle: Note\n---\n${body}`;
}

/** Puts the scripted server back to an earlier point that holds `version` with `body`, as a whole database: the door, the edges and the listing agree, and the item keeps its placements only where the point holds them. */
function putBack(
  h: FolderHarness,
  rows: Map<string, DoorItem>,
  edges: EdgeDoor,
  version: number,
  body: string,
  placements: "kept" | "dropped",
): void {
  rows.set(ID, note(version, body));
  const placed = [...edges.edges.values()].filter(
    (edge) => edge.from_id === ID && edge.edge_type === "in-folder",
  );
  if (placements === "dropped") {
    for (const edge of placed) edges.edges.delete(edge.id);
  }
  h.items["core.note"]![0]!.item = {
    id: ID,
    version,
    properties: { title: "Note", body },
    ...(placements === "kept" && placed.length > 0
      ? {
          edges: {
            "in-folder": {
              data: placed.map((edge) => wireEdge(edge)),
              next_cursor: null,
            },
          },
        }
      : {}),
  };
}

function copies(h: FolderHarness): Array<Record<string, unknown>> {
  return sentCreates(h).filter((sent) => sent.conflicted_copy_of !== undefined);
}

describe("a file whose base is unproven", () => {
  it("adopts a file whose text equals the item's current text, whatever version it names, and sends nothing", async () => {
    await restored("unproven-adopted", lined(1, "three\n"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentUpdates(harness!), "the file's text went as an edit").toEqual(
      [],
    );
    expect(copies(harness!), "a file equal to the item became a copy").toEqual(
      [],
    );
    const again = await harness!.folder.push();
    expect(
      again.ok && again.value.scan.flagged,
      "the adopted file stayed held",
    ).toEqual([]);
  });

  it("binds a file only behind the item at the version it names, and makes no copy", async () => {
    await restored("unproven-behind", lined(2, "two\n"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(copies(harness!), "a file only behind became a copy").toEqual([]);
    expect(sentUpdates(harness!), "a file only behind went as an edit").toEqual(
      [],
    );
    // The witness: the history was read, so the version it names was compared.
    expect(
      harness!.server.requests.some((request) =>
        request.pathname.endsWith(`/items/${ID}/versions`),
      ),
    ).toBe(true);
  });

  it("keeps a file whose text the item never held as a conflicted copy, bound to an id made for it, and leaves the original alone", async () => {
    const rows = await restored("unproven-copy", lined(2, "mine\n"));
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const asked = copies(harness!);
    expect(asked).toHaveLength(1);
    const copy = asked[0]!;
    expect(copy.conflicted_copy_of).toBe(ID);
    expect(typeof copy.id).toBe("string");
    expect(copy.id).not.toBe(ID);
    expect((copy.properties as Record<string, unknown>).body).toBe("mine\n");
    for (const field of ["source", "source_id", "mode", "state", "edges"]) {
      expect(copy, `the copy named ${field}`).not.toHaveProperty(field);
    }
    expect(sentUpdates(harness!), "the original was edited").toEqual([]);
    expect(rows.get(ID)?.properties.body).toBe("three\n");
    expect(rows.get(String(copy.id))?.properties.body).toBe("mine\n");
    expect(
      readFileSync(join(harness!.dir, "Note.md"), "utf8"),
      "the person's file was written over",
    ).toContain("mine\n");
    const again = await harness!.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(copies(harness!), "a second copy was asked for").toHaveLength(1);
    // The original has no placement in the folder, so once the copy lands the person's file keeps its path and the original is written beside it.
    expect(read(harness!, "Note.md")).toContain(
      `marfa_id: ${String(copy.id)}\n`,
    );
    expect(read(harness!, "Note.md")).toContain("mine\n");
    expect(read(harness!, "Note (2).md")).toContain(`marfa_id: ${ID}\n`);
    expect(read(harness!, "Note (2).md")).toContain("three\n");
  });

  it("sends a later save of a file bound to its copy as an edit of the copy", async () => {
    await restored("unproven-copy-later", lined(2, "mine\n"));
    expect((await harness!.folder.push()).ok).toBe(true);
    const [copy] = copies(harness!);
    const path = join(harness!.dir, "Note.md");
    writeFileSync(
      path,
      readFileSync(path, "utf8").replace("mine", "mine, more"),
    );
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(copies(harness!), "a copy of the copy was asked for").toHaveLength(
      1,
    );
    expect(
      sentUpdates(harness!).map((update) => update.id),
      "the save did not reach the copy",
    ).toContain(String(copy!.id));
    expect(sentUpdates(harness!).map((update) => update.id)).not.toContain(ID);
  });

  it("asks again under a fresh id when the server says the copy's id is another item's", async () => {
    let refused = 0;
    let rows: Map<string, DoorItem> | undefined;
    rows = await restored("unproven-copy-id-reused", lined(2, "mine\n"), {
      creating: (answer, request) => {
        const sent = JSON.parse(request.body) as Record<string, unknown>;
        if (sent.conflicted_copy_of !== undefined && refused === 0) {
          refused += 1;
          // Another item holds the id, so the door writes no copy under it.
          rows?.set(String(sent.id), note(1, "another item\n"));
          return refusal(409, "id_reused", "The id names another item");
        }
        return answer;
      },
    });
    expect((await harness!.folder.push()).ok).toBe(true);
    // The fresh id goes on the next drain, as a released write does.
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const asked = copies(harness!);
    expect(refused).toBe(1);
    expect(asked.length).toBeGreaterThanOrEqual(2);
    expect(asked[1]!.id).not.toBe(asked[0]!.id);
    expect(
      harness!.server.requests
        .filter(
          (request) =>
            request.method === "POST" &&
            request.pathname === "/items" &&
            request.body.includes("conflicted_copy_of"),
        )
        .map((request) => request.headers["idempotency-key"]),
      "the copy went again under the key the refusal was kept under",
    ).toSatisfy((keys: unknown[]) => new Set(keys).size === keys.length);
  });

  it("keeps the file bound to its copy when the server refuses the copy, and asks for no other", async () => {
    await restored("unproven-copy-refused", lined(2, "mine\n"), {
      refuseCopies: true,
    });
    expect((await harness!.folder.push()).ok).toBe(true);
    const queue = await harness!.folder.device().queue();
    expect(
      queue.ok && queue.value.map((row) => [row.kind, row.verdict, row.reason]),
    ).toContainEqual(["create_item", "blocked", "server_restored"]);
    const again = await harness!.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(copies(harness!), "a second copy was asked for").toHaveLength(1);
    expect(
      sentCreates(harness!).filter(
        (sent) => sent.conflicted_copy_of === undefined,
      ),
    ).toEqual([]);
    expect(read(harness!, "Note.md")).toContain("mine\n");
    expect(
      readdirSync(harness!.dir).filter((name) => name.endsWith(".md")),
      "the original was written beside a copy that never landed",
    ).toEqual(["Note.md"]);
  });

  it.each([
    ["lower", 2],
    ["equal", 3],
    ["higher", 4],
  ])(
    "keeps as a copy a file whose text differs from the item's at its number and now, its number %s than the item's",
    async (label, line) => {
      await restored(`unproven-number-${label}`, lined(line, "neither\n"));
      expect((await harness!.folder.push()).ok).toBe(true);
      expect(copies(harness!).map((copy) => copy.conflicted_copy_of)).toEqual([
        ID,
      ]);
      expect(sentUpdates(harness!)).toEqual([]);
    },
  );

  it("makes a copy of a file whose version line names a version ahead of the item", async () => {
    await restored("unproven-ahead", lined(99, "three\nand more\n"));
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(copies(harness!)).toHaveLength(1);
    expect(sentUpdates(harness!)).toEqual([]);
  });

  it("keeps a file held after its edit's base is gone through later saves until it is judged", async () => {
    harness = await folderHarness("unproven-held-later-save", {
      items: {
        "core.note": [
          {
            item: {
              id: ID,
              version: 1,
              properties: { title: "Note", body: "one\n" },
            },
          },
        ],
      },
    });
    // The history cannot be read, so the file waits to be judged across both pushes.
    harness.server.answer(
      "GET",
      `/items/${ID}/versions`,
      refusal(503, "unavailable", "The fixture's history is down"),
    );
    const rows = scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const path = join(harness.dir, "Note.md");
    rows.set(ID, { ...note(2, "two, elsewhere\n"), version: 2 });
    writeFileSync(path, readFileSync(path, "utf8").replace("one", "mine"));
    const first = await harness.folder.push();
    expect(first.ok).toBe(true);
    // The witness: the first save went, and the server refused its base.
    expect(sentUpdates(harness).map((update) => update.id)).toEqual([ID]);
    expect(
      first.ok && first.value.drain.verdicts.map((verdict) => verdict.reason),
    ).toContain("ancestor_unavailable");
    writeFileSync(
      path,
      readFileSync(path, "utf8").replace("mine", "mine, more"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentUpdates(harness).map((update) => update.id),
      "a later save of a held file was sent",
    ).toEqual([ID]);
    expect(
      read(harness, "Note.md"),
      "the pull wrote the copy over the file",
    ).toContain("mine, more\n");
    expect(
      pushed.ok && pushed.value.scan.flagged.map((file) => file.flag),
    ).toEqual(["judging"]);
  });

  it("holds a file whose recorded version a restored copy no longer holds, and keeps it as a copy rather than writing over it", async () => {
    harness = await folderHarness("unproven-restored-below", {
      items: {
        "core.note": [
          {
            item: {
              id: ID,
              version: 3,
              properties: { title: "Note", body: "three\n" },
            },
          },
        ],
      },
    });
    const rows = scriptFolderWrites(harness, {
      door: (door) =>
        door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]),
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(read(harness, "Note.md")).toContain("three\n");
    // The server is put back to before version 3: its copy and the device's go back to 2.
    rows.set(ID, note(2, "two, restored\n"));
    harness.items["core.note"]![0]!.item = {
      id: ID,
      version: 2,
      properties: { title: "Note", body: "two, restored\n" },
    };
    expect((await harness.folder.hydrate()).ok).toBe(true);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      read(harness, "Note.md"),
      "the restored copy was written over the file",
    ).toContain("three\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
      ID,
    ]);
    expect(sentUpdates(harness)).toEqual([]);
  });

  it.each([
    ["to a lower version", "nothing", 2],
    ["to a lower version", "a tag add from outside the file", 2],
    ["to a lower version", "an extension write", 2],
    ["to the same version with other content", "nothing", 3],
    [
      "to the same version with other content",
      "a tag add from outside the file",
      3,
    ],
    ["to the same version with other content", "an extension write", 3],
  ] as const)(
    "holds a file whose server is put back %s while %s waits, keeps its text on disk, and sends the waiting write once the server answers",
    async (_kind, waits, restoredVersion) => {
      const tagging = waits === "a tag add from outside the file";
      const extending = waits === "an extension write";
      harness = await folderHarness(
        `unproven-restored-waiting-${restoredVersion}-${tagging ? "tag" : extending ? "extension" : "none"}`,
        {
          items: {
            "core.note": [
              {
                item: {
                  id: ID,
                  version: 3,
                  properties: { title: "Note", body: "three\n" },
                },
              },
            ],
          },
        },
      );
      let down = true;
      const edges = new EdgeDoor();
      const rows = scriptFolderWrites(harness, {
        edges,
        door: (door) =>
          door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]),
        tagging: () =>
          down
            ? refusal(503, "unavailable", "The fixture's tags are down")
            : undefined,
      });
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(read(harness, "Note.md")).toContain("three\n");
      if (tagging) {
        expect((await harness.folder.device().addTag(ID, "outside")).ok).toBe(
          true,
        );
        expect((await harness.folder.push()).ok).toBe(true);
        const queue = await harness.folder.device().queue();
        // The witness: the add was sent, refused for now, and still waits.
        expect(
          queue.ok &&
            queue.value
              .filter((write) => write.verdict === null)
              .map((write) => write.kind),
          JSON.stringify(queue),
        ).toEqual(["add_tag"]);
        expect(read(harness, "Note.md")).toContain('tags: ["outside"]\n');
        // The waiting write alone holds nothing while the server stays as it was.
        const again = await harness.folder.push();
        expect(
          again.ok && [
            ...again.value.scan.flagged,
            ...(again.value.pull?.flagged ?? []),
          ],
          JSON.stringify(again),
        ).toEqual([]);
      }
      const restored = `${restoredVersion}, restored\n`;
      // A point before version 3 predates the placement the first pull made.
      putBack(
        harness,
        rows,
        edges,
        restoredVersion,
        restored,
        restoredVersion < 3 ? "dropped" : "kept",
      );
      expect((await harness.folder.hydrate()).ok).toBe(true);
      if (extending) {
        const queued = await harness.folder
          .device()
          .writeExtension(ID, "probe", { a: 1 });
        expect(queued.ok, JSON.stringify(queued)).toBe(true);
      }
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(
        read(harness, "Note.md"),
        "the restored item was written over the file",
      ).toContain("three\n");
      expect(
        pulled.ok && pulled.value.flagged.map((file) => [file.path, file.flag]),
      ).toEqual([["Note.md", "unproven"]]);
      down = false;
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const texts = readdirSync(harness.dir)
        .filter((name) => name.endsWith(".md"))
        .map((name) => read(harness!, name));
      expect(
        texts.filter((text) => text.includes("three\n")),
        "the file's text left the disk",
      ).toHaveLength(1);
      expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
        ID,
      ]);
      expect(sentUpdates(harness)).toEqual([]);
      if (tagging) {
        expect(rows.get(ID)?.tags, "the waiting tag add was not sent").toEqual([
          "outside",
        ]);
      }
      if (tagging || extending) {
        const queue = await harness.folder.device().queue();
        expect(
          queue.ok && queue.value.filter((write) => write.verdict === null),
          JSON.stringify(queue),
        ).toEqual([]);
      }
    },
  );

  it.each([
    ["to a lower version", 2],
    ["to the same version with other content", 3],
  ] as const)(
    "keeps the text of a file whose own edit waits when its server is put back %s, as one copy, and leaves the edit blocked",
    async (_kind, restoredVersion) => {
      harness = await folderHarness(
        `unproven-restored-own-${restoredVersion}`,
        {
          items: {
            "core.note": [
              {
                item: {
                  id: ID,
                  version: 3,
                  properties: { title: "Note", body: "three\n" },
                },
              },
            ],
          },
        },
      );
      let down = true;
      const edges = new EdgeDoor();
      const rows = scriptFolderWrites(harness, {
        edges,
        door: (door) =>
          door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]),
        updating: () =>
          down
            ? refusal(503, "unavailable", "The fixture's edits are down")
            : undefined,
      });
      expect((await harness.folder.pull()).ok).toBe(true);
      const path = join(harness.dir, "Note.md");
      writeFileSync(path, readFileSync(path, "utf8").replace("three", "mine"));
      expect((await harness.folder.push()).ok).toBe(true);
      // The witness: the edit was sent, refused for now, and still waits.
      expect(sentUpdates(harness).map((update) => update.id)).toEqual([ID]);
      const restored = `${restoredVersion}, restored\n`;
      // A point before version 3 predates the placement the first pull made.
      putBack(
        harness,
        rows,
        edges,
        restoredVersion,
        restored,
        restoredVersion < 3 ? "dropped" : "kept",
      );
      expect((await harness.folder.hydrate()).ok).toBe(true);
      const pulled = await harness.folder.pull();
      expect(
        pulled.ok && pulled.value.flagged.map((file) => [file.path, file.flag]),
        JSON.stringify(pulled),
      ).toEqual([["Note.md", "unproven"]]);
      expect(
        read(harness, "Note.md"),
        "the restored item was written over the file",
      ).toContain("mine\n");
      down = false;
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(
        pushed.ok &&
          pushed.value.drain.verdicts
            .filter((verdict) => verdict.kind === "update_item")
            .map((verdict) => [verdict.verdict, verdict.reason]),
      ).toEqual([["blocked", "ancestor_unavailable"]]);
      expect((await harness.folder.push()).ok).toBe(true);
      const texts = readdirSync(harness.dir)
        .filter((name) => name.endsWith(".md"))
        .map((name) => read(harness!, name));
      expect(
        texts.filter((text) => text.includes("mine\n")),
        "the file's text left the disk",
      ).toHaveLength(1);
      expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
        ID,
      ]);
      expect(rows.get(ID)?.properties.body).toBe(restored);
    },
  );

  it("adds the tags a judged file holds that the item lacks, and removes none and moves no state", async () => {
    const judged = `---\nmarfa_id: ${ID}\nmarfa_version: 3\ntitle: Note\ntags:\n  - mine\nstate: archived\n---\nthree\n`;
    await restored("unproven-adds-only", judged, {
      door: (door) => door.rows.set(ID, note(3, "three\n", ["elsewhere"])),
    });
    expect((await harness!.folder.push()).ok).toBe(true);
    const tagWrites = () =>
      harness!.server.requests
        .filter((request) => /^\/items\/[^/]+\/tags/.test(request.pathname))
        .map(
          (request) =>
            `${request.method} ${decodeURIComponent(request.pathname.split("/").at(-1) ?? "")} ${request.body}`,
        );
    expect(tagWrites()).toEqual([`POST tags {"tags":["mine"]}`]);
    expect(
      harness!.server.requests.some((request) =>
        request.pathname.endsWith("/transition"),
      ),
      "the file's state line moved the item's state",
    ).toBe(false);
    // The judged file never showed the tag added elsewhere, so saving it again removes nothing while the item is at the version it carried.
    const path = join(harness!.dir, "Note.md");
    expect(readFileSync(path, "utf8")).toContain("  - elsewhere\n");
    writeFileSync(path, judged.replace("three\n", "three, mine\n"));
    const again = await harness!.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(tagWrites().filter((write) => write.startsWith("DELETE"))).toEqual(
      [],
    );
    expect(
      again.ok &&
        again.value.scan.flagged
          .filter((file) => file.flag === "behind")
          .map((file) => file.reason),
    ).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the tag “elsewhere” or change the state to archived, because /,
      ),
    );
    expect(
      harness!.server.requests.some((request) =>
        request.pathname.endsWith("/transition"),
      ),
      "a save of the judged buffer moved the item's state",
    ).toBe(false);
    // The witness: once the folder writes the file at a later version, a tag the person takes out of it is removed.
    const later = readFileSync(path, "utf8");
    expect(later).toMatch(/^marfa_version: 4$/m);
    writeFileSync(path, later.replace("  - mine\n", ""));
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(tagWrites().filter((write) => write.startsWith("DELETE"))).toEqual([
      "DELETE mine {}",
    ]);
  });

  it("goes back to the original, held, when its copy is withdrawn, and judges the file again once it changes", async () => {
    await restored("unproven-copy-withdrawn", lined(2, "mine\n"), {
      refuseCopies: true,
    });
    expect((await harness!.folder.push()).ok).toBe(true);
    const queue = await harness!.folder.device().queue();
    const create = queue.ok
      ? queue.value.find((row) => row.kind === "create_item")
      : undefined;
    expect(create).toBeDefined();
    expect((await harness!.folder.device().withdraw(create!.id)).ok).toBe(true);
    const held = await harness!.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    expect(
      held.ok &&
        held.value.pull?.flagged.map((file) => [file.flag, file.reason]),
    ).toEqual([["unproven", "the conflicted copy asked for it was withdrawn"]]);
    expect(
      copies(harness!),
      "the withdrawn copy was asked for again",
    ).toHaveLength(1);
    expect(
      sentCreates(harness!).filter(
        (sent) => sent.conflicted_copy_of === undefined,
      ),
      "the file went as a new item",
    ).toEqual([]);
    const path = join(harness!.dir, "Note.md");
    writeFileSync(
      path,
      readFileSync(path, "utf8").replace("mine", "mine, again"),
    );
    expect((await harness!.folder.push()).ok).toBe(true);
    expect(copies(harness!)).toHaveLength(2);
  });

  it("lets go of a file deleted while it waits to be judged, and moves nothing to the bin", async () => {
    await restored("unproven-deleted", lined(2, "mine\n"));
    expect((await harness!.folder.scan()).ok).toBe(true);
    const path = join(harness!.dir, "Note.md");
    rmSync(path);
    const pushed = await harness!.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(copies(harness!)).toEqual([]);
    expect(
      harness!.server.requests.some(
        (request) =>
          request.method === "DELETE" && request.pathname === `/items/${ID}`,
      ),
      "the item went to the bin with the file",
    ).toBe(false);
    expect(existsSync(path), "the pull wrote the item back").toBe(true);
  });
});

type Waits =
  "nothing" | "a tag add from outside the file" | "the file's own edit";

const THIRD = "01a00000-0000-7000-8000-0000000c0003";

/** Holds a file as a copy after a restore hold, with the restored original placed at `restoredAt` and, where `third` is set, a third item placed at the file's path ahead of the copy. Answers where each item stands. */
async function restoreHoldCopy(
  label: string,
  restoredVersion: number,
  waits: Waits,
  {
    restoredAt,
    third = false,
    refusing,
    stopping = false,
    crashing = false,
  }: {
    restoredAt: string;
    third?: boolean;
    stopping?: boolean;
    crashing?: boolean;
    refusing?:
      | "the move of its placement"
      | "every change to its placement"
      | "the copy's create"
      | "its first move, then sees another Mac's move";
  },
): Promise<{
  copy: string;
  onDisk: Record<string, string>;
  standing: (id: string) => unknown[];
  h: FolderHarness;
  edges: EdgeDoor;
  answerCopies: () => void;
}> {
  const tagging = waits === "a tag add from outside the file";
  const own = waits === "the file's own edit";
  const edges = new EdgeDoor();
  const theCopy = (id: string) => id !== ID && id !== THIRD;
  if (
    refusing === "the move of its placement" ||
    refusing === "every change to its placement"
  ) {
    edges.placing = (edge) => {
      const held = edges.edges.get(edge.id);
      return theCopy(edge.from_id) &&
        held !== undefined &&
        (refusing === "every change to its placement" ||
          held.properties?.path !== edge.properties?.path)
        ? refusal(403, "forbidden", "The fixture refuses the move")
        : undefined;
    };
  }
  if (refusing === "its first move, then sees another Mac's move") {
    let tries = 0;
    edges.placing = (edge) => {
      const held = edges.edges.get(edge.id);
      if (
        !theCopy(edge.from_id) ||
        held === undefined ||
        held.properties?.path === edge.properties?.path
      ) {
        return undefined;
      }
      tries += 1;
      if (tries === 1) {
        return refusal(503, "unavailable", "The fixture's edges are down");
      }
      if (tries > 2) return undefined;
      // Another Mac's move lands just before this one is sent again.
      edges.relocate(edge.from_id, held.to_id, "Elsewhere (2).md");
      return answers.edgeVersionConflict(wireEdge(edges.edges.get(edge.id)!));
    };
  }
  let copying = refusing !== "the copy's create";
  harness = await folderHarness(label, {
    items: {
      "core.note": [
        {
          item: {
            id: ID,
            version: 3,
            properties: { title: "Note", body: "three\n" },
          },
        },
      ],
    },
  });
  let down = true;
  const rows: Map<string, DoorItem> = scriptFolderWrites(harness, {
    edges,
    door: (door) => door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]),
    creating: (answer, request) => {
      const sent = JSON.parse(request.body) as Record<string, unknown>;
      if (copying || sent.conflicted_copy_of === undefined) return answer;
      // The door writes the copy before this answer replaces its own, so the copy is taken back out.
      rows.delete(String(sent.id));
      return refusal(503, "unavailable", "The fixture's server is busy");
    },
    tagging: () =>
      down && tagging
        ? refusal(503, "unavailable", "The fixture's tags are down")
        : undefined,
    updating: () =>
      down && own
        ? refusal(503, "unavailable", "The fixture's edits are down")
        : undefined,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  expect((await harness.folder.push()).ok).toBe(true);
  if (tagging) {
    expect((await harness.folder.device().addTag(ID, "outside")).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
  }
  if (own) {
    const path = join(harness.dir, "Note.md");
    writeFileSync(path, readFileSync(path, "utf8").replace("three", "mine"));
    expect((await harness.folder.push()).ok).toBe(true);
  }
  const [placed] = [...edges.edges.values()].filter(
    (edge) => edge.from_id === ID && edge.edge_type === "in-folder",
  );
  // The point put back holds the original's placement as it was then.
  placed!.properties = { ...placed!.properties, path: restoredAt };
  if (third) {
    // Made before the original's placement, so it ranks ahead of the copy's.
    const thirdPlaced = {
      id: "01a00000-0000-7000-8000-0000000c0e03",
      from_id: THIRD,
      to_id: placed!.to_id,
      edge_type: "in-folder",
      properties: { path: "Note.md" },
      version: 1,
      created_at: "2026-09-01T00:00:00.000Z",
    };
    edges.edges.set(thirdPlaced.id, thirdPlaced);
    rows.set(THIRD, {
      ...note(1, "third\n"),
      properties: { title: "Third", body: "third\n" },
    });
    harness.items["core.note"]!.push({
      item: {
        id: THIRD,
        version: 1,
        properties: { title: "Third", body: "third\n" },
        edges: {
          "in-folder": { data: [wireEdge(thirdPlaced)], next_cursor: null },
        },
      },
    });
  }
  putBack(
    harness,
    rows,
    edges,
    restoredVersion,
    `${restoredVersion}, restored\n`,
    "kept",
  );
  expect((await harness.folder.hydrate()).ok).toBe(true);
  const pulled = await harness.folder.pull();
  expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
  down = false;
  const h = harness;
  if (stopping || crashing) {
    // The pass stops after the copy lands and before it moves the copy's placement, or ends after the copy is bound and before its create is sent.
    const cut = await withFault(
      stopping ? "copy-placement-move-fails" : "crash-after-copy-bound=Note.md",
      () => h.folder.push(),
    ).catch((error: unknown) => error);
    expect(
      cut instanceof Error || !(cut as { ok: boolean }).ok,
      JSON.stringify(cut),
    ).toBe(true);
  }
  for (let pass = 0; pass < 2; pass += 1) {
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  }
  const [copy] = copies(h).map((sent) => String(sent.id));
  const standing = (id: string) =>
    [...edges.edges.values()]
      .filter((edge) => edge.edge_type === "in-folder" && edge.from_id === id)
      .map((edge) => edge.properties?.path);
  const onDisk = Object.fromEntries(
    readdirSync(h.dir)
      .filter((name) => name.endsWith(".md"))
      .map((name) => [/marfa_id: (\S+)/.exec(read(h, name))?.[1] ?? "", name]),
  );
  return {
    copy: copy!,
    onDisk,
    standing,
    h,
    edges,
    answerCopies: () => (copying = true),
  };
}

const RESTORE_KINDS = [
  ["to a lower version", 2],
  ["to the same version with other content", 3],
] as const;

const WAITS: readonly Waits[] = [
  "nothing",
  "a tag add from outside the file",
  "the file's own edit",
];

const RESTORE_ROWS = RESTORE_KINDS.flatMap(([kind, version]) =>
  WAITS.map((waits) => [kind, waits, version] as const),
);

const REFUSED_ROWS = RESTORE_KINDS.flatMap(([kind, version]) =>
  (["the move of its placement", "every change to its placement"] as const).map(
    (refused) => [kind, refused, version] as const,
  ),
);

function rowLabel(name: string, version: number, waits: Waits): string {
  return `${name}-${version}-${waits === "nothing" ? "none" : waits === "the file's own edit" ? "own" : "tag"}`;
}

describe("a conflicted copy a restore hold keeps", () => {
  it.each(RESTORE_ROWS)(
    "places the copy of a file whose server is put back %s while %s waits at the numbered path it lands at, and leaves the original one placement",
    async (_kind, waits, restoredVersion) => {
      const { copy, onDisk, standing } = await restoreHoldCopy(
        rowLabel("unproven-copy-placed", restoredVersion, waits),
        restoredVersion,
        waits,
        { restoredAt: "Note.md" },
      );
      expect(onDisk[ID]).toBe("Note.md");
      expect(onDisk[copy]).toBe("Note (2).md");
      expect(standing(ID), "the original's placements").toEqual(["Note.md"]);
      expect(standing(copy), "the copy's placements").toEqual(["Note (2).md"]);
    },
  );

  it.each(RESTORE_ROWS)(
    "keeps the person's file at its path and places its copy there when the server is put back %s with the original placed at another path, while %s waits",
    async (_kind, waits, restoredVersion) => {
      const { copy, onDisk, standing, h } = await restoreHoldCopy(
        rowLabel("unproven-copy-elsewhere", restoredVersion, waits),
        restoredVersion,
        waits,
        { restoredAt: "Elsewhere.md" },
      );
      expect(onDisk[copy], "where the person's file is").toBe("Note.md");
      expect(read(h, "Note.md")).toContain(
        waits === "the file's own edit" ? "mine\n" : "three\n",
      );
      expect(onDisk[ID], "where the original is written").toBe("Elsewhere.md");
      expect(standing(copy), "the copy's placements").toEqual(["Note.md"]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
    },
  );

  it.each(RESTORE_ROWS)(
    "keeps the person's file at its path and places its copy there on the next pass when the server is put back %s with the original placed at another path while %s waits, and the device stops after the copy lands and before it moves the copy's placement",
    async (_kind, waits, restoredVersion) => {
      const { copy, onDisk, standing, h } = await restoreHoldCopy(
        rowLabel("unproven-copy-stopped", restoredVersion, waits),
        restoredVersion,
        waits,
        { restoredAt: "Elsewhere.md", stopping: true },
      );
      expect(onDisk[copy], "where the person's file is").toBe("Note.md");
      expect(read(h, "Note.md")).toContain(
        waits === "the file's own edit" ? "mine\n" : "three\n",
      );
      expect(existsSync(join(h.dir, "Elsewhere (2).md"))).toBe(false);
      expect(onDisk[ID], "where the original is written").toBe("Elsewhere.md");
      expect(standing(copy), "the copy's placements").toEqual(["Note.md"]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
      expect(
        h.server.requests
          .filter(
            (request) =>
              request.method === "PATCH" && request.body.includes('"path":'),
          )
          .map((request) => JSON.parse(request.body).properties.path),
        "the moves of a placement the device sent",
      ).toEqual(["Note.md"]);
    },
  );

  it.each(RESTORE_ROWS)(
    "keeps the person's file at its path and places its copy there when the server is put back %s with the original placed at another path while %s waits, and the device ends after binding the copy and before sending it",
    async (_kind, waits, restoredVersion) => {
      const { copy, onDisk, standing, h } = await restoreHoldCopy(
        rowLabel("unproven-copy-crashed", restoredVersion, waits),
        restoredVersion,
        waits,
        { restoredAt: "Elsewhere.md", crashing: true },
      );
      expect(onDisk[copy], "where the person's file is").toBe("Note.md");
      expect(read(h, "Note.md")).toContain(
        waits === "the file's own edit" ? "mine\n" : "three\n",
      );
      expect(existsSync(join(h.dir, "Elsewhere (2).md"))).toBe(false);
      expect(onDisk[ID], "where the original is written").toBe("Elsewhere.md");
      expect(standing(copy), "the copy's placements").toEqual(["Note.md"]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
      expect(
        h.server.requests
          .filter(
            (request) =>
              request.method === "PATCH" && request.body.includes('"path":'),
          )
          .map((request) => JSON.parse(request.body).properties.path),
        "the moves of a placement the device sent",
      ).toEqual(["Note.md"]);
    },
  );

  it.each(REFUSED_ROWS)(
    "keeps the person's file at its path when the server is put back %s with the original placed at another path and refuses %s",
    async (_kind, refused, restoredVersion) => {
      const { copy, onDisk, standing, h } = await restoreHoldCopy(
        `unproven-copy-refused-${restoredVersion}-${refused === "every change to its placement" ? "all" : "move"}`,
        restoredVersion,
        "nothing",
        { restoredAt: "Elsewhere.md", refusing: refused },
      );
      const moves = h.server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.body.includes('"path":'),
      );
      // The witness: the device asked once to move the copy's placement to the file's path.
      expect(
        moves.map((request) => JSON.parse(request.body).properties.path),
      ).toEqual(["Note.md"]);
      expect(onDisk[copy], "where the person's file is").toBe("Note.md");
      expect(read(h, "Note.md")).toContain("three\n");
      expect(standing(copy), "the copy's placements").toEqual(["Elsewhere.md"]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
    },
  );

  it.each(RESTORE_KINDS)(
    "sends no placement write for a copy whose create is unanswered, and places it where the person moved its file once it lands, when the server is put back %s with the original placed at another path",
    async (_kind, restoredVersion) => {
      const { copy, onDisk, standing, h, answerCopies } = await restoreHoldCopy(
        rowLabel("unproven-copy-unanswered", restoredVersion, "nothing"),
        restoredVersion,
        "nothing",
        { restoredAt: "Elsewhere.md", refusing: "the copy's create" },
      );
      const placementWrites = () =>
        h.server.requests.filter(
          (request) =>
            request.pathname.startsWith("/edges") &&
            (request.method === "PATCH" || request.body.includes(copy)),
        );
      // The copy was asked for, and the file is bound to it.
      expect(copy).toBeDefined();
      expect(onDisk[copy] ?? onDisk[ID], "where the person's file is").toBe(
        "Note.md",
      );
      expect(read(h, "Note.md")).toContain("three\n");
      expect(placementWrites(), "a placement write for the copy").toEqual([]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
      renameSync(join(h.dir, "Note.md"), join(h.dir, "Mine.md"));
      for (let pass = 0; pass < 2; pass += 1) {
        expect((await h.folder.push()).ok).toBe(true);
      }
      expect(read(h, "Mine.md")).toContain("three\n");
      expect(
        placementWrites(),
        "a placement write for the copy after the rename",
      ).toEqual([]);
      answerCopies();
      for (let pass = 0; pass < 2; pass += 1) {
        expect((await h.folder.push()).ok).toBe(true);
      }
      // The witness: once the copy lands, the device moves its placement to where the file is.
      expect(
        placementWrites()
          .map((request) => JSON.parse(request.body).properties?.path)
          .filter((path) => path !== undefined),
      ).toEqual(["Mine.md"]);
      expect(read(h, "Mine.md"), "the file once the copy lands").toContain(
        `marfa_id: ${copy}\n`,
      );
      expect(standing(copy), "the copy's placements").toEqual(["Mine.md"]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
    },
  );

  it.each(RESTORE_KINDS)(
    "keeps the person's file at its path and asks nothing more when the server is put back %s with the original placed at another path, the server is unavailable for the copy's first move, and another Mac moves the copy's placement before the move is sent again",
    async (_kind, restoredVersion) => {
      const { copy, onDisk, standing, h } = await restoreHoldCopy(
        rowLabel("unproven-copy-move-down", restoredVersion, "nothing"),
        restoredVersion,
        "nothing",
        {
          restoredAt: "Elsewhere.md",
          refusing: "its first move, then sees another Mac's move",
        },
      );
      const moves = () =>
        h.server.requests
          .filter(
            (request) =>
              request.method === "PATCH" && request.body.includes('"path":'),
          )
          .map((request) => JSON.parse(request.body).properties.path);
      // The witness: the device sent its move again once the server was back.
      expect(moves()).toEqual(["Note.md", "Note.md"]);
      expect(onDisk[copy], "where the person's file is").toBe("Note.md");
      expect(read(h, "Note.md")).toContain("three\n");
      expect(existsSync(join(h.dir, "Elsewhere (2).md"))).toBe(false);
      expect(standing(copy), "the copy's placements").toEqual([
        "Elsewhere (2).md",
      ]);
      expect(standing(ID), "the original's placements").toEqual([
        "Elsewhere.md",
      ]);
      for (let pass = 0; pass < 2; pass += 1) {
        expect((await h.folder.push()).ok).toBe(true);
      }
      expect(moves(), "moves sent after the refusal").toEqual([
        "Note.md",
        "Note.md",
      ]);
      expect(read(h, "Note.md")).toContain(`marfa_id: ${copy}\n`);
    },
  );

  it.each(RESTORE_KINDS)(
    "follows another Mac's later move of a settled copy's placement as it follows the original's, when the server was put back %s with the original placed at another path",
    async (_kind, restoredVersion) => {
      const { copy, onDisk, standing, h, edges } = await restoreHoldCopy(
        rowLabel("unproven-copy-followed", restoredVersion, "nothing"),
        restoredVersion,
        "nothing",
        { restoredAt: "Elsewhere.md" },
      );
      expect(onDisk[copy], "where the copy settled").toBe("Note.md");
      expect(onDisk[ID], "where the original settled").toBe("Elsewhere.md");
      const renamed: Record<string, [string, string]> = {
        [copy]: ["Mine.md", "Copy moved.md"],
        [ID]: ["Theirs.md", "Original moved.md"],
      };
      edges.placing = (edge) => {
        const [mine, theirs] = renamed[edge.from_id] ?? [];
        const held = edges.edges.get(edge.id);
        if (edge.properties?.path !== mine || held === undefined) {
          return undefined;
        }
        // Another Mac's move lands just before this one.
        edges.relocate(edge.from_id, held.to_id, theirs!);
        return answers.edgeVersionConflict(wireEdge(edges.edges.get(edge.id)!));
      };
      renameSync(join(h.dir, "Note.md"), join(h.dir, "Mine.md"));
      renameSync(join(h.dir, "Elsewhere.md"), join(h.dir, "Theirs.md"));
      for (let pass = 0; pass < 2; pass += 1) {
        const pushed = await h.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      }
      // The witness: an ordinary file renamed here follows the other Mac's move.
      expect(standing(ID), "the original's placements").toEqual([
        "Original moved.md",
      ]);
      expect(read(h, "Original moved.md")).toContain(`marfa_id: ${ID}\n`);
      expect(standing(copy), "the copy's placements").toEqual([
        "Copy moved.md",
      ]);
      expect(read(h, "Copy moved.md")).toContain(`marfa_id: ${copy}\n`);
      expect(existsSync(join(h.dir, "Mine.md")), "the renamed copy").toBe(
        false,
      );
    },
  );
});
