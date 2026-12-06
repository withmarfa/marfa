import { renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { refusal } from "../../device/marfa-answers.js";
import type { FolderDoor, DoorItem } from "../../device/folder-door.js";
import { CONFLICTED_COPY_TAG } from "../../device/folder-door.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { withFault } from "../../utils/device-faults.js";
import { asStoreBeforeFolderBases } from "./harness.js";
import type { FolderHarness } from "./harness.js";
import { read, saveAtomically, sentUpdates } from "./folders.shared.js";
import {
  ID,
  copies,
  filesIn,
  lined,
  note,
  restored,
  serveHeld,
} from "./folders-unproven.shared.js";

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
});
