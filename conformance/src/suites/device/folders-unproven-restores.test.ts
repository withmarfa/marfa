import { renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import {
  copyItemEvent,
  copyLiveReplay,
  refusal,
  wireEdge,
  wireItem,
} from "../../device/marfa-answers.js";
import type { FolderDoor, DoorItem } from "../../device/folder-door.js";
import { CONFLICTED_COPY_TAG } from "../../device/folder-door.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { withFault } from "../../utils/device-faults.js";
import {
  asStoreBeforeFingerprints,
  asStoreBeforeFolderBases,
  folderHarness,
} from "./harness.js";
import type { FolderHarness } from "./harness.js";
import {
  edit,
  frontOf,
  put,
  read,
  saveAtomically,
  scriptFolderWrites,
  sentEdgeWrites,
  sentUpdates,
} from "./folders.shared.js";
import {
  ID,
  copies,
  filesIn,
  lined,
  note,
  restored,
  serveHeld,
} from "./folders-unproven.shared.js";

const SHELF = "01a00000-0000-7000-8000-0000000c05e1";
const OTHER = "01a00000-0000-7000-8000-0000000c05e2";

const harnesses: FolderHarness[] = [];

afterEach(async () => {
  for (const harness of harnesses.splice(0)) await harness.stop();
});

function kept<T extends FolderHarness>(harness: T): T {
  harnesses.push(harness);
  return harness;
}

async function pushed(harness: FolderHarness): Promise<void> {
  const result = await harness.folder.push();
  expect(result.ok, JSON.stringify(result)).toBe(true);
}

/** Puts the server back to a point where it holds version 3 of the item with `properties`, as a restore does, and the device reads it again. */
async function restoreTo(
  harness: FolderHarness,
  rows: Map<string, DoorItem>,
  properties: Record<string, unknown>,
): Promise<void> {
  rows.set(ID, { ...rows.get(ID)!, properties, version: 3 });
  harness.items["core.note"]![0]!.item = { id: ID, version: 3, properties };
  expect((await harness.folder.hydrate()).ok).toBe(true);
}

describe("a folder across a restore", () => {
  const counted = { title: "Note", body: "three\n", count: 1 };

  it.each([
    [
      "holds the same content spelled another way",
      { count: 1, body: "three\n", title: "Note" },
      false,
    ],
    [
      "holds other content under the same number",
      { count: 1, body: "three, restored\n", title: "Note" },
      true,
    ],
  ] as const)(
    "sends an edit of a file whose version the restored server %s only where the content is the same",
    async (_label, properties, differs) => {
      const made = await restored(
        `restore-respelled-${differs ? "other" : "same"}`,
        undefined,
        {
          properties: counted,
        },
      );
      const harness = kept(made.harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(read(harness, "Note.md")).toContain("three\n");
      // Keys in another order and a whole number written as a decimal: the values the server stores are the same.
      harness.server.respelled = (text) =>
        text.replaceAll('"count":1,', '"count":1.0,');
      await restoreTo(harness, made.rows, { ...properties });
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      saveAtomically(
        harness,
        "Note.md",
        read(harness, "Note.md").replace("three\n", "three, mine\n"),
      );
      await pushed(harness);
      if (differs) {
        expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
          ID,
        ]);
        expect(
          sentUpdates(harness),
          "the restored item was overwritten",
        ).toEqual([]);
        expect(made.rows.get(ID)?.properties.body).toBe("three, restored\n");
      } else {
        expect(copies(harness), "a respelled item made a copy").toEqual([]);
        expect(sentUpdates(harness).map((update) => update.id)).toEqual([ID]);
        expect(made.rows.get(ID)?.properties.body).toBe("three, mine\n");
      }
    },
  );

  it.each([
    ["the same content", "three\n", false],
    ["other content", "three, restored\n", true],
  ] as const)(
    "keeps the file's text where a server put back from data made before fingerprints answers none yet for %s under the file's number",
    async (_label, body, differs) => {
      const made = await restored(
        `restore-unfilled-${differs ? "other" : "same"}`,
        undefined,
      );
      const harness = kept(made.harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      // The server has not filled the fingerprints of the versions it was put back with.
      harness.server.fingerprintsWithheld = true;
      await restoreTo(harness, made.rows, { title: "Note", body });
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(
        read(harness, "Note.md"),
        "the restored copy was written over the file",
      ).toContain("three\n");
      saveAtomically(
        harness,
        "Note.md",
        read(harness, "Note.md").replace("three\n", "three, mine\n"),
      );
      await pushed(harness);
      if (differs) {
        expect(
          sentUpdates(harness),
          "the restored item was overwritten",
        ).toEqual([]);
        expect(made.rows.get(ID)?.properties.body).toBe("three, restored\n");
        expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
          ID,
        ]);
      } else {
        expect(sentUpdates(harness).map((update) => update.id)).toEqual([ID]);
        expect(made.rows.get(ID)?.properties.body).toBe("three, mine\n");
        expect(copies(harness)).toEqual([]);
      }
    },
  );

  it("records version 1 for a copy the server acknowledges after it moved on elsewhere, and sends no whole replace over it", async () => {
    let door: FolderDoor | undefined;
    let repeated = false;
    const made = await restored("copy-acknowledged-moved", lined(2, "mine\n"), {
      door: (held) => {
        door = held;
      },
      creating: (answer, request) => {
        const sent = JSON.parse(request.body) as Record<string, unknown>;
        if (sent.conflicted_copy_of === undefined || repeated) return answer;
        repeated = true;
        // The copy was written, another writer edited it, and this answer is the repeat of a request whose first answer was lost.
        const id = String(sent.id);
        const first = door!.rows.get(id)!;
        door!.keepHistory(id, [first]);
        door!.rows.set(id, {
          ...first,
          properties: { ...first.properties, body: "elsewhere\n" },
          version: 2,
        });
        return door!.create(sent as never).answer;
      },
    });
    const harness = kept(made.harness);
    await pushed(harness);
    const [copy] = copies(harness);
    const id = String(copy!.id);
    expect(made.rows.get(id)?.version).toBe(2);
    const shown = read(harness, "Note.md");
    if (shown.includes("mine\n")) {
      expect(
        shown,
        "the file's own text was given the answered version",
      ).not.toContain("marfa_version: 2");
    }
    // The editor never reloaded: its buffer holds the text the copy was made from.
    saveAtomically(harness, "Note.md", lined(2, "mine, more\n"));
    await pushed(harness);
    await pushed(harness);
    for (const update of sentUpdates(harness).filter(
      (update) => update.id === id,
    )) {
      expect(
        update.body.version === 2 && update.body.properties_mode === "replace",
        `a whole replace went over the copy's newer version: ${JSON.stringify(update.body)}`,
      ).toBe(false);
    }
    const texts = [...made.rows.values()].map((row) =>
      String(row.properties.body),
    );
    const onDisk = Object.values(filesIn(harness)).map((file) => file.body);
    expect(
      [...texts, ...onDisk].some((text) => text.includes("elsewhere")),
    ).toBe(true);
    expect(
      [...texts, ...onDisk].some((text) => text.includes(", more")),
      "the person's save was lost",
    ).toBe(true);
    expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
  });

  it("moves no file of a conflicted copy and its original made before the upgrade", async () => {
    const made = await restored("keep-both-upgrade", undefined);
    const harness = kept(made.harness);
    const copyId = "01a00000-0000-7000-8000-0000000c0002";
    made.rows.set(copyId, {
      ...note(1, "the other side\n", [CONFLICTED_COPY_TAG]),
      derivedFrom: { id: "01a00000-0000-7000-8000-0000000c0003", target: ID },
    });
    serveHeld(harness, made);
    expect((await harness.folder.hydrate()).ok).toBe(true);
    // The push places both files' items, as it would without the upgrade.
    await pushed(harness);
    const before = filesIn(harness);
    expect(
      Object.values(before)
        .map((file) => file.id)
        .sort(),
    ).toEqual([ID, copyId].sort());
    asStoreBeforeFolderBases(join(harness.dir, ".marfa", "core.sqlite"));
    const writes = () =>
      harness.server.requests
        .filter(
          (request) =>
            request.method !== "GET" &&
            !request.pathname.startsWith("/folders/"),
        )
        .map((request) => `${request.method} ${request.pathname}`);
    const writesBefore = writes().length;
    await pushed(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(filesIn(harness), "a file moved across the upgrade").toEqual(before);
    expect(copies(harness)).toEqual([]);
    expect(writes().slice(writesBefore), "the upgrade sent a write").toEqual(
      [],
    );
    // The witness: an edit after the upgrade is sent.
    saveAtomically(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("three\n", "three, mine\n"),
    );
    await pushed(harness);
    expect(sentUpdates(harness).map((update) => update.id)).toEqual([ID]);
  });

  describe("a file bound to a copy not yet answered", () => {
    async function pending(label: string) {
      let failing = true;
      let held: Map<string, DoorItem> | undefined;
      const made = await restored(label, lined(2, "mine\n"), {
        creating: (answer, request) => {
          const sent = JSON.parse(request.body) as Record<string, unknown>;
          if (sent.conflicted_copy_of === undefined || !failing) return answer;
          held?.delete(String(sent.id));
          return refusal(503, "unavailable", "The fixture's server is busy");
        },
      });
      held = made.rows;
      kept(made.harness);
      return { ...made, stopFailing: () => (failing = false) };
    }

    it("keeps the copy for a file renamed while it waits, and moves nothing to the bin", async () => {
      const made = await pending("copy-pending-renamed");
      const { harness } = made;
      await pushed(harness);
      expect(copies(harness).length).toBeGreaterThan(0);
      renameSync(join(harness.dir, "Note.md"), join(harness.dir, "Renamed.md"));
      await pushed(harness);
      made.stopFailing();
      await pushed(harness);
      await pushed(harness);
      const ids = new Set(copies(harness).map((copy) => String(copy.id)));
      expect(ids.size, "the rename asked for another copy").toBe(1);
      const [id] = [...ids];
      expect(made.rows.get(id!)?.properties.body).toBe("mine\n");
      const files = filesIn(harness);
      expect(files["Renamed.md"]).toEqual({ id, body: "mine\n" });
      expect(files["Note.md"]).toEqual({ id: ID, body: "three\n" });
      expect(
        harness.server.requests.some((request) => request.method === "DELETE"),
        "an item went to the bin",
      ).toBe(false);
      expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
    });

    it("keeps the copy of a file deleted after its request went unanswered, which the server may have made, and moves nothing to the bin", async () => {
      const made = await pending("copy-pending-deleted-sent");
      const { harness } = made;
      await pushed(harness);
      expect(copies(harness).length).toBeGreaterThan(0);
      rmSync(join(harness.dir, "Note.md"));
      await pushed(harness);
      await pastTheGrace();
      await pushed(harness);
      made.stopFailing();
      await pushed(harness);
      await pushed(harness);
      const ids = new Set(copies(harness).map((copy) => String(copy.id)));
      expect(ids.size).toBe(1);
      const [copy] = [...ids];
      // Once the copy is made, the person's delete of its file is a delete of the copy, which goes to the bin with its text.
      const deletes = harness.server.requests.filter(
        (request) =>
          request.method === "DELETE" && request.pathname.startsWith("/items/"),
      );
      expect(
        deletes
          .map((request) => request.pathname)
          .filter((path) => path !== `/items/${copy!}`),
      ).toEqual([]);
      const made201 = harness.server.requests.findIndex(
        (request) =>
          request.method === "POST" &&
          request.body.includes("conflicted_copy_of"),
      );
      for (const removal of deletes) {
        expect(harness.server.requests.indexOf(removal)).toBeGreaterThan(
          made201,
        );
      }
      expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    });
  });

  it("withdraws the copy of a file deleted before its request was sent, and moves nothing to the bin", async () => {
    const made = await restored("copy-unsent-deleted", lined(2, "mine\n"));
    const harness = kept(made.harness);
    const cut = await withFault("crash-after-copy-bound=Note.md", () =>
      harness.folder.push(),
    ).catch((error: unknown) => error);
    expect(
      cut instanceof Error || !(cut as { ok: boolean }).ok,
      JSON.stringify(cut),
    ).toBe(true);
    // The witness: the copy was asked for in the store, and never sent.
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok &&
        queued.value.filter((row) => row.kind === "create_item").length,
    ).toBe(1);
    expect(copies(harness)).toEqual([]);
    rmSync(join(harness.dir, "Note.md"));
    await pushed(harness);
    await pastTheGrace();
    await pushed(harness);
    await pushed(harness);
    expect(copies(harness), "the copy of a deleted file was asked for").toEqual(
      [],
    );
    expect(
      harness.server.requests.some((request) => request.method === "DELETE"),
      "an item went to the bin",
    ).toBe(false);
    expect(filesIn(harness)).toEqual({
      "Note.md": { id: ID, body: "three\n" },
    });
    const queue = await harness.folder.device().queue();
    expect(
      queue.ok && queue.value.filter((row) => row.kind === "create_item"),
    ).toEqual([]);
  });

  describe("a crash while a file is judged", () => {
    async function crashed(label: string, fault: string, placed?: string) {
      const made = await restored(
        label,
        lined(2, "mine\n"),
        placed === undefined ? {} : { placed },
      );
      const harness = kept(made.harness);
      const cut = await withFault(fault, () => harness.folder.push()).catch(
        (error: unknown) => error,
      );
      expect(
        cut instanceof Error || !(cut as { ok: boolean }).ok,
        JSON.stringify(cut),
      ).toBe(true);
      return made;
    }

    const points = [
      [
        "once the file is held to be judged",
        "crash-while-judging=Note.md",
        undefined,
        "Note.md",
      ],
      [
        "once the copy is asked for and the file bound to it",
        "crash-after-copy-bound=Note.md",
        undefined,
        "Note.md",
      ],
      [
        "once the pull has moved the copy file and not yet bound its new path",
        "crash-after-move-rename=Note (2).md",
        "Note.md",
        "Note (2).md",
      ],
    ] as const;

    it.each(points)(
      "makes one copy bound to the person's file after a crash %s",
      async (_when, fault, placed, copied) => {
        const made = await crashed(
          `copy-crash-${fault.split("=")[0]!}`,
          fault,
          placed,
        );
        const { harness } = made;
        await pushed(harness);
        await pushed(harness);
        const ids = new Set(copies(harness).map((copy) => String(copy.id)));
        expect(ids.size, "a second copy was asked for").toBe(1);
        const [id] = [...ids];
        expect(made.rows.get(id!)?.properties.body).toBe("mine\n");
        expect(filesIn(harness)[copied]).toEqual({ id, body: "mine\n" });
        expect(
          Object.values(filesIn(harness)).filter((file) => file.id === ID),
        ).toEqual([{ id: ID, body: "three\n" }]);
        expect(sentUpdates(harness).map((update) => update.id)).not.toContain(
          ID,
        );
        expect(
          harness.server.requests.some(
            (request) => request.method === "DELETE",
          ),
          "an item went to the bin",
        ).toBe(false);
      },
    );
  });

  it("sends each save of a buffer that never reloads as an edit of the copy, across the copy landing and the pull writing its id", async () => {
    const made = await restored("copy-buffer-continues", lined(2, "mine\n"));
    const harness = kept(made.harness);
    await pushed(harness);
    const [copy] = copies(harness);
    const id = String(copy!.id);
    expect(
      read(harness, "Note.md"),
      "the pull did not write the copy's id",
    ).toContain(`marfa_id: ${id}`);
    for (const body of [
      "mine, more\n",
      "mine, more, again\n",
      "mine, more, again, and more\n",
    ]) {
      // The editor's buffer still names the original and the version it was opened at.
      saveAtomically(harness, "Note.md", lined(2, body));
      await pushed(harness);
      expect(made.rows.get(id)?.properties.body).toBe(body);
    }
    expect(copies(harness), "a save became a copy of the copy").toHaveLength(1);
    expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(
      [...made.rows.values()].filter((row) => row.derivedFrom !== undefined),
    ).toHaveLength(1);
  });

  it("asks again for a refused copy a person releases, under the id it recorded and a fresh key", async () => {
    let refused = false;
    let held: Map<string, DoorItem> | undefined;
    const made = await restored("copy-released", lined(2, "mine\n"), {
      creating: (answer, request) => {
        const sent = JSON.parse(request.body) as Record<string, unknown>;
        if (sent.conflicted_copy_of === undefined || refused) return answer;
        refused = true;
        held?.delete(String(sent.id));
        return refusal(403, "forbidden", "The fixture refuses the copy once");
      },
    });
    held = made.rows;
    const harness = kept(made.harness);
    await pushed(harness);
    const queue = await harness.folder.device().queue();
    const blocked = queue.ok
      ? queue.value.find((row) => row.kind === "create_item")
      : undefined;
    expect(blocked?.verdict).toBe("blocked");
    const released = await harness.folder.device().release({ id: blocked!.id });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    await pushed(harness);
    await pushed(harness);
    const asks = harness.server.requests.filter(
      (request) =>
        request.method === "POST" &&
        request.pathname === "/items" &&
        request.body.includes("conflicted_copy_of"),
    );
    expect(asks).toHaveLength(2);
    const [first, second] = asks.map(
      (request) => JSON.parse(request.body) as Record<string, unknown>,
    );
    expect(second!.id).toBe(first!.id);
    expect(asks[1]!.headers["idempotency-key"]).not.toBe(
      asks[0]!.headers["idempotency-key"],
    );
    expect(made.rows.get(String(first!.id))?.properties.body).toBe("mine\n");
    expect(read(harness, "Note.md")).toContain(
      `marfa_id: ${String(first!.id)}`,
    );
    expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
  });

  it.each([
    ["the same text, which is adopted", "three\n", false],
    ["other text, which becomes a copy", "two, restored\n", true],
  ] as const)(
    "adds the edge lines of a judged file the restored item lacks, when it holds %s, and keeps them in the file",
    async (_label, body, differs) => {
      const made = await restored(
        `judged-lines-${differs ? "copy" : "adopted"}`,
        undefined,
        {
          others: [
            { id: SHELF, properties: { title: "Shelf", body: "" } },
            { id: OTHER, properties: { title: "Other", body: "" } },
          ],
        },
      );
      const harness = kept(made.harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      // Put back to before version 3, so the file's recorded version is gone and the file is judged; the restored item holds an edge the file never showed.
      made.rows.set(ID, {
        ...made.rows.get(ID)!,
        properties: { title: "Note", body },
        version: 2,
      });
      const unshown = {
        id: "01a00000-0000-7000-8000-0000000c0e01",
        from_id: ID,
        to_id: OTHER,
        edge_type: "about",
      };
      made.edges.hold(unshown);
      harness.items["core.note"]![0]!.item = {
        id: ID,
        version: 2,
        properties: { title: "Note", body },
        edges: { about: { data: [wireEdge(unshown)], next_cursor: null } },
      };
      expect((await harness.folder.hydrate()).ok).toBe(true);
      edit(harness, "Note.md", /marfa_id:/, 'about: ["[[Shelf]]"]\nmarfa_id:');
      await pushed(harness);
      const [copy] = copies(harness);
      expect(copy === undefined, "the judgment was not the one asked for").toBe(
        !differs,
      );
      const judged = differs ? String(copy!.id) : ID;
      expect(sentUpdates(harness), "the judged file went as an edit").toEqual(
        [],
      );
      // Only the line added, never the edge the file did not show taken away.
      expect(
        sentEdgeWrites(harness),
        "the file's edge line was never sent",
      ).toEqual([`create ${judged} about ${SHELF}`]);
      if (differs) {
        const first = (sent: (pathname: string, body: string) => boolean) =>
          harness.server.requests.findIndex(
            (request) =>
              request.method === "POST" && sent(request.pathname, request.body),
          );
        expect(
          first(
            (pathname, sent) =>
              pathname === "/edges" && sent.includes('"about"'),
          ),
          "the copy's edge went before the copy landed",
        ).toBeGreaterThan(
          first(
            (pathname, sent) =>
              pathname === "/items" && sent.includes("conflicted_copy_of"),
          ),
        );
      }
      // The server's item changes, and the pull writes the file again from what the server holds.
      const later = { title: "Note", body: "three\nlater\n" };
      const row = made.rows.get(judged)!;
      made.rows.set(judged, {
        ...row,
        properties: later,
        version: row.version + 1,
      });
      const served = harness.items["core.note"]!;
      const own: Record<string, { data: unknown[]; next_cursor: null }> = {};
      for (const edge of made.edges.edges.values()) {
        if (edge.from_id !== judged) continue;
        (own[edge.edge_type ?? "references"] ??= {
          data: [],
          next_cursor: null,
        }).data.push(wireEdge(edge));
      }
      const item = {
        id: judged,
        version: row.version + 1,
        properties: later,
        edges: own,
      };
      if (differs) served.push({ item });
      else served[0]!.item = item;
      expect((await harness.folder.hydrate()).ok).toBe(true);
      expect((await harness.folder.pull()).ok).toBe(true);
      const [name, file] =
        Object.entries(filesIn(harness)).find(
          ([, held]) => held.id === judged,
        ) ?? [];
      expect(file?.body).toBe("three\nlater\n");
      expect(
        frontOf(harness, name!),
        "the pull wrote the file without its edge line",
      ).toContain("[[Shelf]]");
      // The witness: once the file shows an edge, taking its line out removes it.
      const shown = [...made.edges.edges.values()]
        .filter((edge) => edge.from_id === judged && edge.edge_type === "about")
        .map((edge) => `delete ${edge.id}`)
        .sort();
      // The copy holds the restored item's edge too (`versions/copy-edges-own`).
      expect(shown).toHaveLength(2);
      edit(harness, name!, /^about:.*\n(?: {2}- .*\n)*/m, "");
      await pushed(harness);
      expect(
        sentEdgeWrites(harness)
          .filter((write) => write.startsWith("delete"))
          .sort(),
      ).toEqual(shown);
    },
  );

  it.each([
    ["takes the line out", true],
    ["keeps the line", false],
  ] as const)(
    "judges the edge line a file showed before its server was put back as the person's, when the save that becomes a copy %s",
    async (_label, removes) => {
      const shelved = {
        id: "01a00000-0000-7000-8000-0000000c0e02",
        from_id: ID,
        to_id: SHELF,
        edge_type: "about",
      };
      const made = await restored(
        `copy-shown-line-${removes ? "out" : "kept"}`,
        undefined,
        {
          others: [{ id: SHELF, properties: { title: "Shelf", body: "" } }],
          edges: [shelved],
        },
      );
      const harness = kept(made.harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(frontOf(harness, "Note.md"), "the line the file shows").toContain(
        "[[Shelf]]",
      );
      const restoredAs = { title: "Note", body: "three, restored\n" };
      made.rows.set(ID, {
        ...made.rows.get(ID)!,
        properties: restoredAs,
        version: 3,
      });
      harness.items["core.note"]![0]!.item = {
        id: ID,
        version: 3,
        properties: restoredAs,
        edges: {
          about: {
            data: [wireEdge(made.edges.edges.get(shelved.id)!)],
            next_cursor: null,
          },
        },
      };
      expect((await harness.folder.hydrate()).ok).toBe(true);
      expect((await harness.folder.pull()).ok).toBe(true);
      let saved = read(harness, "Note.md").replace("three\n", "three, mine\n");
      if (removes) saved = saved.replace(/^about:.*\n(?: {2}- .*\n)*/m, "");
      saveAtomically(harness, "Note.md", saved);
      await pushed(harness);
      await pushed(harness);
      const [asked] = copies(harness);
      expect(asked?.conflicted_copy_of, "the save became a copy").toBe(ID);
      const copy = String(asked!.id);
      const copied = [...made.edges.edges.values()].filter(
        (edge) => edge.from_id === copy && edge.edge_type === "about",
      );
      const [name, file] =
        Object.entries(filesIn(harness)).find(([, held]) => held.id === copy) ??
        [];
      expect(file?.body).toBe("three, mine\n");
      if (removes) {
        expect(copied, "the copy's edge the person took out").toEqual([]);
        expect(frontOf(harness, name!)).not.toContain("[[Shelf]]");
      } else {
        // The witness: the copy takes the original's edge, and the file keeps its line.
        expect(copied.map((edge) => edge.to_id)).toEqual([SHELF]);
        expect(frontOf(harness, name!)).toContain("[[Shelf]]");
      }
      expect(made.edges.edges.has(shelved.id), "the original's own edge").toBe(
        true,
      );
    },
  );

  it("keeps the edge whose line a pull wrote into the file under the same version line after a buffer was read, when that buffer's save becomes a copy", async () => {
    const made = await restored("copy-unshown-line", undefined, {
      others: [{ id: SHELF, properties: { title: "Shelf", body: "" } }],
    });
    const harness = kept(made.harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const buffer = read(harness, "Note.md");
    const shelved = {
      id: "01a00000-0000-7000-8000-0000000c0e03",
      from_id: ID,
      to_id: SHELF,
      edge_type: "about",
    };
    made.edges.create(shelved);
    const edges = {
      about: {
        data: [wireEdge(made.edges.edges.get(shelved.id)!)],
        next_cursor: null,
      },
    };
    harness.items["core.note"]![0]!.item.edges = edges;
    await pushed(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const pulled = read(harness, "Note.md");
    expect(pulled, "the pull wrote the line").toContain("[[Shelf]]");
    expect(pulled, "under the buffer's version line").toContain(
      "marfa_version: 3\n",
    );
    const restoredAs = { title: "Note", body: "three, restored\n" };
    made.rows.set(ID, {
      ...made.rows.get(ID)!,
      properties: restoredAs,
      version: 3,
    });
    harness.items["core.note"]![0]!.item = {
      id: ID,
      version: 3,
      properties: restoredAs,
      edges,
    };
    expect((await harness.folder.hydrate()).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    saveAtomically(
      harness,
      "Note.md",
      buffer.replace("three\n", "three, mine\n"),
    );
    await pushed(harness);
    await pushed(harness);
    const [asked] = copies(harness);
    expect(asked?.conflicted_copy_of, "the save became a copy").toBe(ID);
    const copy = String(asked!.id);
    // The witness that a save that becomes a copy removes the copy's edge is "takes the line out" above, where the buffer is the file that showed the line.
    expect(
      [...made.edges.edges.values()]
        .filter((edge) => edge.from_id === copy && edge.edge_type === "about")
        .map((edge) => edge.to_id),
      "the copy's edge the buffer never showed",
    ).toEqual([SHELF]);
    const [name, file] =
      Object.entries(filesIn(harness)).find(([, held]) => held.id === copy) ??
      [];
    expect(file?.body).toBe("three, mine\n");
    expect(frontOf(harness, name!)).toContain("[[Shelf]]");
  });

  it("keeps the edge whose line a pull wrote into the file under the same version line after a buffer was read, when an answered edit and a pull of only its version line came between and that buffer's save becomes a copy", async () => {
    const made = await restored("copy-unshown-line-answered", undefined, {
      others: [{ id: SHELF, properties: { title: "Shelf", body: "" } }],
    });
    const harness = kept(made.harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const buffer = read(harness, "Note.md");
    const shelved = {
      id: "01a00000-0000-7000-8000-0000000c0e04",
      from_id: ID,
      to_id: SHELF,
      edge_type: "about",
    };
    made.edges.create(shelved);
    const edges = {
      about: {
        data: [wireEdge(made.edges.edges.get(shelved.id)!)],
        next_cursor: null,
      },
    };
    harness.items["core.note"]![0]!.item.edges = edges;
    await pushed(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const pulled = read(harness, "Note.md");
    expect(pulled, "the pull wrote the line").toContain("[[Shelf]]");
    expect(pulled, "under the buffer's version line").toContain(
      "marfa_version: 3\n",
    );
    edit(harness, "Note.md", "three\n", "three, edited\n");
    await pushed(harness);
    const answered = made.rows.get(ID)!;
    expect(answered.version, "the edit was answered").toBe(4);
    harness.items["core.note"]![0]!.item = {
      id: ID,
      version: 4,
      properties: answered.properties,
      edges,
    };
    expect((await harness.folder.hydrate()).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    const landed = read(harness, "Note.md");
    expect(landed, "the pull wrote only the version line").toBe(
      pulled
        .replace("three\n", "three, edited\n")
        .replace("marfa_version: 3\n", "marfa_version: 4\n"),
    );
    const restoredAs = { title: "Note", body: "three, restored\n" };
    made.rows.set(ID, { ...answered, properties: restoredAs, version: 3 });
    harness.items["core.note"]![0]!.item = {
      id: ID,
      version: 3,
      properties: restoredAs,
      edges,
    };
    expect((await harness.folder.hydrate()).ok).toBe(true);
    saveAtomically(
      harness,
      "Note.md",
      buffer.replace("three\n", "three, mine\n"),
    );
    await pushed(harness);
    await pushed(harness);
    const [asked] = copies(harness);
    expect(asked?.conflicted_copy_of, "the save became a copy").toBe(ID);
    const copy = String(asked!.id);
    // The witness that a save that becomes a copy removes the copy's edge is "takes the line out" above, where the buffer is the file that showed the line.
    expect(
      [...made.edges.edges.values()]
        .filter((edge) => edge.from_id === copy && edge.edge_type === "about")
        .map((edge) => edge.to_id),
      "the copy's edge the buffer never showed",
    ).toEqual([SHELF]);
    const [name, file] =
      Object.entries(filesIn(harness)).find(([, held]) => held.id === copy) ??
      [];
    expect(file?.body).toBe("three, mine\n");
    expect(frontOf(harness, name!)).toContain("[[Shelf]]");
  });

  it.each([
    ["added after the buffer was read, which it keeps", true],
    ["the buffer showed and the person takes out, which it removes", false],
  ] as const)(
    "judges a copy's edge on a save of a buffer naming the copy that becomes a copy of it after a second restore, for an edge %s",
    async (_label, later) => {
      const shelved = {
        id: "01a00000-0000-7000-8000-0000000c0e06",
        from_id: ID,
        to_id: SHELF,
        edge_type: "about",
      };
      const made = await restored(
        `copy-of-copy-line-${later ? "later" : "shown"}`,
        undefined,
        {
          others: [
            { id: SHELF, properties: { title: "Shelf", body: "" } },
            { id: OTHER, properties: { title: "Other", body: "" } },
          ],
          edges: [shelved],
        },
      );
      const harness = kept(made.harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      const restoredAs = { title: "Note", body: "three, restored\n" };
      made.rows.set(ID, {
        ...made.rows.get(ID)!,
        properties: restoredAs,
        version: 3,
      });
      harness.items["core.note"]![0]!.item = {
        id: ID,
        version: 3,
        properties: restoredAs,
        edges: {
          about: {
            data: [wireEdge(made.edges.edges.get(shelved.id)!)],
            next_cursor: null,
          },
        },
      };
      expect((await harness.folder.hydrate()).ok).toBe(true);
      expect((await harness.folder.pull()).ok).toBe(true);
      saveAtomically(
        harness,
        "Note.md",
        read(harness, "Note.md").replace("three\n", "three, mine\n"),
      );
      await pushed(harness);
      await pushed(harness);
      const [asked] = copies(harness);
      expect(asked?.conflicted_copy_of, "the save became a copy").toBe(ID);
      const copy = String(asked!.id);
      const [name] =
        Object.entries(filesIn(harness)).find(([, held]) => held.id === copy) ??
        [];
      expect(frontOf(harness, name!)).toContain("marfa_version: 1\n");
      expect(frontOf(harness, name!)).toContain("[[Shelf]]");
      const own = () => {
        const listed: Record<string, { data: unknown[]; next_cursor: null }> =
          {};
        for (const edge of made.edges.edges.values()) {
          if (edge.from_id !== copy) continue;
          (listed[edge.edge_type ?? "references"] ??= {
            data: [],
            next_cursor: null,
          }).data.push(wireEdge(edge));
        }
        return listed;
      };
      const row = made.rows.get(copy)!;
      const served = {
        item: {
          id: copy,
          version: 1,
          properties: row.properties,
          edges: own(),
        },
        tags: row.tags ?? [],
      };
      harness.items["core.note"]!.push(served);
      const buffer = read(harness, name!);
      if (later) {
        // Another Mac adds an edge to the copy, which moves neither its version nor its content (`versions/update-edges-only`).
        made.edges.create({
          id: "01a00000-0000-7000-8000-0000000c0e07",
          from_id: copy,
          to_id: OTHER,
          edge_type: "about",
        });
        served.item.edges = own();
        expect((await harness.folder.hydrate()).ok).toBe(true);
        expect((await harness.folder.pull()).ok).toBe(true);
        const pulled = frontOf(harness, name!);
        expect(pulled, "the pull wrote the line").toContain("[[Other]]");
        expect(pulled, "under the buffer's version line").toContain(
          "marfa_version: 1\n",
        );
      }
      const copyRestored = { title: "Note", body: "three, restored again\n" };
      made.rows.set(copy, { ...row, properties: copyRestored, version: 1 });
      served.item.properties = copyRestored;
      expect((await harness.folder.hydrate()).ok).toBe(true);
      let saved = buffer.replace("three, mine\n", "three, mine again\n");
      if (!later) saved = saved.replace(/^about:.*\n(?: {2}- .*\n)*/m, "");
      saveAtomically(harness, name!, saved);
      await pushed(harness);
      await pushed(harness);
      const second = copies(harness).find(
        (sent) => sent.conflicted_copy_of === copy,
      );
      expect(second, "the save became a copy of the copy").toBeDefined();
      const secondEdges = [...made.edges.edges.values()]
        .filter(
          (edge) =>
            edge.from_id === String(second!.id) && edge.edge_type === "about",
        )
        .map((edge) => edge.to_id)
        .sort();
      if (later) {
        expect(secondEdges, "the copy's edge the buffer never showed").toEqual(
          [SHELF, OTHER].sort(),
        );
      } else {
        // The witness: on the same path, a line the buffer showed and the person took out is removed.
        expect(secondEdges, "the edge whose line the person took out").toEqual(
          [],
        );
      }
    },
  );
});

describe("a folder across an upgrade", () => {
  /** A save from a buffer of version 1, made after another machine retitled the note, merged to version 3 and drained with no pull after it, so the folder has not yet taken its answer. */
  async function mergedUntaken(label: string, id: string) {
    const harness = kept(
      await folderHarness(label, {
        items: {
          "core.note": [
            {
              item: {
                id,
                version: 1,
                properties: {
                  title: "Note",
                  body: "as read\n",
                  status: "draft",
                },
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
                properties: {
                  title: "NOTE",
                  body: "as read\n",
                  status: "draft",
                },
              }),
            ),
          ]),
        ],
      }),
    );
    let door: FolderDoor | undefined;
    const rows = scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    const buffer = read(harness, "Note.md");
    door!.update(id, { properties: { title: "NOTE" }, version: 1 });
    await pushed(harness);
    const done = buffer.replace("status: draft", "status: done");
    put(harness, "Note.md", done);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.device().drain()).ok).toBe(true);
    expect(rows.get(id)).toMatchObject({
      version: 3,
      properties: { title: "NOTE", status: "done" },
    });
    return {
      harness,
      rows,
      again: done.replace("status: done", "status: review"),
    };
  }

  it("holds a save on a merged edit's answer an upgrade kept no sent content for, and sends it as a diff where the content was kept", async () => {
    // The witness: with the content the edit sent kept, the next save from the buffer is a diff of it.
    const compared = await mergedUntaken(
      "merged-kept",
      "01a00000-0000-7000-8000-0000000c0f01",
    );
    put(compared.harness, "Note.md", compared.again);
    await pushed(compared.harness);
    expect(
      sentUpdates(compared.harness)
        .slice(1)
        .map((update) => [update.body.version, update.body.properties]),
    ).toEqual([[3, { status: "review" }]]);

    const id = "01a00000-0000-7000-8000-0000000c0f02";
    const made = await mergedUntaken("merged-unkept-upgrade", id);
    asStoreBeforeFingerprints(join(made.harness.dir, ".marfa", "core.sqlite"));
    put(made.harness, "Note.md", made.again);
    const result = await made.harness.folder.push();
    expect(result.ok, JSON.stringify(result)).toBe(true);
    expect(
      sentUpdates(made.harness).slice(1),
      "a save with nothing kept to compare it with was sent, taking back the other machine's title",
    ).toEqual([]);
    expect(
      result.ok &&
        result.value.scan.flagged.map((file) => [file.path, file.flag]),
    ).toEqual([["Note.md", "unproven"]]);
    expect(made.rows.get(id)?.properties).toEqual({
      title: "NOTE",
      body: "as read\n",
      status: "done",
    });
    const texts = Object.keys(filesIn(made.harness)).map((name) =>
      read(made.harness, name),
    );
    expect(
      texts.some((text) => text.includes("status: review")),
      "the person's save left the disk",
    ).toBe(true);
  });
});
