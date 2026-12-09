import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { refusal } from "../../device/marfa-answers.js";
import type { DoorItem } from "../../device/folder-door.js";
import type { FolderHarness } from "./harness.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { withFault } from "../../utils/device-faults.js";
import { pollUntil } from "../../utils/wait.js";
import { saveAtomically, sentCreates, sentUpdates } from "./folders.shared.js";
import {
  ID,
  anotherDirectory,
  copies,
  filesIn,
  lined,
  restored,
  type RestoredOptions,
} from "./folders-unproven.shared.js";

const harnesses: FolderHarness[] = [];

const OTHER = "01a00000-0000-7000-8000-0000000c0002";

/** The original holds an `about` edge to another note, which its conflicted copy is given (`versions/copy-edges-own`). */
const edged: Pick<RestoredOptions, "edges" | "others"> = {
  others: [{ id: OTHER, properties: { title: "Other", body: "" } }],
  edges: [
    {
      id: "01a00000-0000-7000-8000-0000000c0e02",
      from_id: ID,
      to_id: OTHER,
      edge_type: "about",
    },
  ],
};

/** The `about` edges `from` holds on the server. */
function aboutEdges(made: Pending, from: string): string[] {
  return [...made.edges.edges.values()]
    .filter((edge) => edge.from_id === from && edge.edge_type === "about")
    .map((edge) => edge.to_id);
}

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

/** A directory whose file is bound to a conflicted copy the server answers 503 until `stopFailing` or refuses after `refuseCopies`, and a second directory of the folder on this Mac. */
async function pendingCopy(
  label: string,
  options: Pick<
    RestoredOptions,
    "at" | "settings" | "edges" | "others" | "placed"
  > = {},
) {
  let answering: "busy" | "refused" | "open" = "busy";
  let updates: "busy" | "open" = "open";
  let held: Map<string, DoorItem> | undefined;
  const made = await restored(label, lined(2, "mine\n"), {
    ...options,
    updating: () =>
      updates === "busy"
        ? refusal(503, "unavailable", "The fixture's server is busy")
        : undefined,
    creating: (answer, request) => {
      const sent = JSON.parse(request.body) as Record<string, unknown>;
      if (sent.conflicted_copy_of === undefined || answering === "open")
        return answer;
      // The door writes the copy before this answer replaces its own, so the copy is taken back out.
      held?.delete(String(sent.id));
      return answering === "busy"
        ? refusal(503, "unavailable", "The fixture's server is busy")
        : refusal(403, "forbidden", "The fixture refuses the copy");
    },
  });
  held = made.rows;
  const first = kept(made.harness);
  await pushed(first);
  const [asked] = copies(first);
  expect(asked, "the first directory asked for no copy").toBeDefined();
  const second = kept(
    await anotherDirectory(first, `${label}-b`, { sameMac: true }),
  );
  expect((await second.folder.hydrate()).ok).toBe(true);
  expect(filesIn(second)).toEqual({});
  return {
    ...made,
    first,
    second,
    copy: String(asked!.id),
    stopFailing: () => (answering = "open"),
    holdUpdates: () => (updates = "busy"),
    openUpdates: () => (updates = "open"),
    refuseCopies: () => (answering = "refused"),
  };
}

type Pending = Awaited<ReturnType<typeof pendingCopy>>;

/** The requests for `copy` a directory's queue holds. */
async function asking(directory: FolderHarness, copy: string) {
  const queue = await directory.folder.device().queue();
  expect(queue.ok, JSON.stringify(queue)).toBe(true);
  return (queue.ok ? queue.value : []).filter(
    (write) => write.kind === "create_item" && write.item_id === copy,
  );
}

/** The copies asked for, the original's edits and every removal, across both directories. */
function settled(made: Pending) {
  return {
    copies: [...new Set(copies(made.first).map((copy) => String(copy.id)))],
    originalEdits: sentUpdates(made.first).filter((update) => update.id === ID),
    removals: made.first.server.requests
      .filter((request) => request.method === "DELETE")
      .map((request) => `${request.pathname} ${request.body}`),
  };
}

const edits = [
  [
    "saved and not yet looked at there",
    (made: Pending) => {
      // In place, so the moved file keeps the identity the first directory recorded.
      writeFileSync(
        join(made.first.dir, "Note.md"),
        lined(2, "mine, edited\n"),
      );
      return Promise.resolve();
    },
  ],
  [
    "saved and sent there as an edit of the copy",
    async (made: Pending) => {
      saveAtomically(made.first, "Note.md", lined(2, "mine, edited\n"));
      await pushed(made.first);
    },
  ],
] as const;

const moments = [
  ["while its request is unanswered", async () => {}],
  [
    "once the copy landed and before a pull wrote its id into the file",
    async (made: Pending) => {
      made.stopFailing();
      const drained = await made.first.folder.device().drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
      expect(filesIn(made.first)["Note.md"]?.id).toBe(ID);
    },
  ],
  [
    "once a pull wrote the copy's id into the file",
    async (made: Pending) => {
      made.stopFailing();
      await pushed(made.first);
      expect(filesIn(made.first)["Note.md"]).toEqual({
        id: made.copy,
        body: "mine\n",
      });
    },
  ],
] as const;
const [unanswered, landed, written] = moments;

function labelled(prefix: string, when: string): string {
  return `${prefix}-${when.split(" ").slice(-2).join("-")}`;
}

/** Lands the copy and lets a pull write it into the file, then saves an editor's buffer read before the copy was asked for. */
async function savedFromOldBuffer(made: Pending, where: FolderHarness) {
  made.stopFailing();
  for (const directory of [where, made.first, where]) await pushed(directory);
  // The editor followed the file and never reloaded: its buffer still names the original at version 2.
  saveAtomically(where, "Note.md", lined(2, "mine, more\n"));
  await pushed(where);
}

describe("a file bound to a conflicted copy, moved into another directory of the folder on this Mac", () => {
  it.each([unanswered, written])(
    "keeps its copy when moved %s, asks for no second, and sends a later save of a buffer that never reloads as an edit of it",
    async (when, before) => {
      const made = await pendingCopy(labelled("copy-moved", when));
      const { first, second } = made;
      await before(made);
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      await pushed(second);
      await pushed(first);
      made.stopFailing();
      for (const directory of [second, first, second, first]) {
        await pushed(directory);
      }
      expect(settled(made).copies, "the move asked for another copy").toEqual([
        made.copy,
      ]);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
      expect(filesIn(second)["Note.md"]).toEqual({
        id: made.copy,
        body: "mine\n",
      });
      expect(
        Object.values(filesIn(second)).filter((file) => file.body === "mine\n"),
        "the copy was written twice",
      ).toHaveLength(1);
      await savedFromOldBuffer(made, second);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
      const after = settled(made);
      expect(after.copies, "the save became another copy").toEqual([made.copy]);
      expect(after.originalEdits, "the original was edited").toEqual([]);
      expect(after.removals).toEqual([]);
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    },
  );

  it.each([unanswered, written])(
    "keeps the edges its copy took from the original when moved %s, on a later save of a buffer that never reloads",
    async (when, before) => {
      const made = await pendingCopy(labelled("copy-moved-lines", when), edged);
      const { first, second } = made;
      await before(made);
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      await pushed(second);
      await pushed(first);
      made.stopFailing();
      for (const directory of [second, first, second, first]) {
        await pushed(directory);
      }
      expect(settled(made).copies).toEqual([made.copy]);
      // The witness: the pull wrote the line of the edge the copy took, which the old buffer lacks.
      expect(readFileSync(join(second.dir, "Note.md"), "utf8")).toMatch(
        /^about: .*Other/m,
      );
      await savedFromOldBuffer(made, second);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
      expect(settled(made).removals).toEqual([]);
      expect(aboutEdges(made, made.copy)).toEqual([OTHER]);
    },
  );

  it("places its copy at the file's path in the directory it moved to while its request is unanswered, where the original is placed at another path", async () => {
    const made = await pendingCopy("copy-moved-elsewhere", {
      placed: "Elsewhere.md",
    });
    const { first, second } = made;
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    await pushed(second);
    await pushed(first);
    made.stopFailing();
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    const standing = (id: string) =>
      [...made.edges.edges.values()]
        .filter((edge) => edge.edge_type === "in-folder" && edge.from_id === id)
        .map((edge) => edge.properties?.path);
    expect(settled(made).copies).toEqual([made.copy]);
    expect(filesIn(second)["Note.md"]).toEqual({
      id: made.copy,
      body: "mine\n",
    });
    expect(filesIn(second)["Elsewhere.md"]?.id).toBe(ID);
    expect(standing(made.copy), "the copy's placements").toEqual(["Note.md"]);
    expect(standing(ID), "the original's placements").toEqual(["Elsewhere.md"]);
  });

  it("keeps its text in a second copy when moved once the copy landed and before a pull wrote its id into the file", async () => {
    const made = await pendingCopy("copy-moved-landed");
    const { first, second } = made;
    await landed[1](made);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    // The file still names the original, and the directory it left no longer asks for the copy, so the move proves nothing and the file is judged afresh.
    const { copies: twice, originalEdits, removals } = settled(made);
    expect(twice).toHaveLength(2);
    expect(twice).toContain(made.copy);
    for (const copy of twice) {
      expect(made.rows.get(copy)?.properties.body).toBe("mine\n");
    }
    expect(
      Object.values(filesIn(second))
        .filter((file) => file.body === "mine\n")
        .map((file) => file.id)
        .sort(),
    ).toEqual([...twice].sort());
    expect(originalEdits, "the original was edited").toEqual([]);
    expect(removals).toEqual([]);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
  });

  it("keeps both texts in two copies when a file is saved at the path it left before the directory it moved to looks", async () => {
    const made = await pendingCopy("copy-moved-resaved");
    const { first, second } = made;
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Moved.md"));
    // An editor that did not follow the move saves its buffer back where the file was.
    writeFileSync(join(first.dir, "Note.md"), lined(2, "mine, saved again\n"));
    await pushed(second);
    made.stopFailing();
    for (const directory of [first, second, first, second]) {
      await pushed(directory);
    }
    // Something stands at the path the file left, so the move proves nothing and the moved file is judged afresh.
    const { copies: twice, originalEdits, removals } = settled(made);
    expect(twice).toHaveLength(2);
    expect(twice).toContain(made.copy);
    const moved = filesIn(second)["Moved.md"];
    const saved = filesIn(first)["Note.md"];
    expect(moved?.body).toBe("mine\n");
    expect(saved?.body).toBe("mine, saved again\n");
    expect([moved?.id, saved?.id].sort()).toEqual([...twice].sort());
    expect(made.rows.get(String(moved?.id))?.properties.body).toBe("mine\n");
    expect(made.rows.get(String(saved?.id))?.properties.body).toBe(
      "mine, saved again\n",
    );
    expect(originalEdits, "the original was edited").toEqual([]);
    expect(removals, "an item went to the bin").toEqual([]);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
  });

  it.each(edits)(
    "keeps an edit %s after its copy was asked for, when the file then moves while the server is busy",
    async (when, edit) => {
      const made = await pendingCopy(labelled("copy-moved-edited", when));
      const { first, second } = made;
      await edit(made);
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      // Two looks while the server is busy: the second finds the binding as the first left it.
      await pushed(second);
      await pushed(second);
      made.stopFailing();
      for (const directory of [second, first, second, first]) {
        await pushed(directory);
      }
      expect(settled(made).copies, "the move asked for another copy").toEqual([
        made.copy,
      ]);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine, edited\n");
      expect(filesIn(second)["Note.md"]).toEqual({
        id: made.copy,
        body: "mine, edited\n",
      });
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
      expect(settled(made).removals).toEqual([]);
    },
  );

  it.each([
    ["", false],
    [
      ", and looks again past the rename grace before the other directory binds it",
      true,
    ],
  ] as const)(
    "makes one copy under a new ID when the directory the file left notices the move before it sent the request for the copy%s",
    async (_, again) => {
      const label = again ? "copy-moved-unsent-again" : "copy-moved-unsent";
      const made = await restored(label, lined(2, "mine\n"));
      const first = kept(made.harness);
      const cut = await withFault("crash-after-copy-bound=Note.md", () =>
        first.folder.push(),
      ).catch((error: unknown) => error);
      expect(
        cut instanceof Error || !(cut as { ok: boolean }).ok,
        JSON.stringify(cut),
      ).toBe(true);
      const queue = await first.folder.device().queue();
      expect(queue.ok, JSON.stringify(queue)).toBe(true);
      const creates = (queue.ok ? queue.value : []).filter(
        (write) => write.kind === "create_item",
      );
      expect(creates, "the push asked for no copy").toHaveLength(1);
      const copy = creates[0]!.item_id!;
      expect(copies(first), "the copy was sent before the move").toEqual([]);
      const second = kept(
        await anotherDirectory(first, `${label}-b`, { sameMac: true }),
      );
      expect((await second.folder.hydrate()).ok).toBe(true);
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      expect((await first.folder.scan()).ok).toBe(true);
      if (again) {
        // A file gone longer than the grace is judged by the sweep, not by the look that first missed it.
        await pastTheGrace();
        expect((await first.folder.scan()).ok).toBe(true);
      }
      // The request was never sent, so the directory the file left withdraws it under `folder-files/unproven-copy-deleted`, and the directory it moved to judges the file afresh.
      expect(await asking(first, copy)).toEqual([]);
      for (const directory of [second, first, second]) await pushed(directory);
      const asked = [...new Set(copies(first).map((sent) => String(sent.id)))];
      expect(asked).toHaveLength(1);
      expect(asked).not.toContain(copy);
      expect(made.rows.get(asked[0]!)?.properties.body).toBe("mine\n");
      expect(filesIn(second)["Note.md"]).toEqual({
        id: asked[0],
        body: "mine\n",
      });
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
      expect(
        first.server.requests.filter((request) => request.method === "DELETE"),
      ).toEqual([]);
    },
  );
});

describe("a file waiting on its conflicted copy, moved into another directory of the folder on this Mac", () => {
  it("asks for the same copy and no other, and makes no item of the file, when the server refuses the copy after the move", async () => {
    const made = await pendingCopy("copy-moved-refused");
    const { first, second } = made;
    // The witness: the directory the file leaves holds its request for the copy.
    expect(await asking(first, made.copy)).toHaveLength(1);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    made.refuseCopies();
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    const asked = [...copies(first)];
    expect(
      asked.length,
      "the move asked for nothing after the first request",
    ).toBeGreaterThan(1);
    expect([...new Set(asked.map((copy) => String(copy.id)))]).toEqual([
      made.copy,
    ]);
    expect(
      sentCreates(first).filter(
        (sent) => sent.conflicted_copy_of === undefined,
      ),
      "the file was made an item of its own",
    ).toEqual([]);
    expect(made.rows.has(made.copy)).toBe(false);
    expect(filesIn(second)["Note.md"]).toEqual({ id: ID, body: "mine\n" });
    expect(
      await asking(first, made.copy),
      "both directories hold a request for the copy",
    ).toEqual([]);
    expect(await asking(second, made.copy)).toHaveLength(1);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it.each([
    ["", false],
    [", with an edit queued behind the request", true],
  ] as const)(
    "leaves no refused write in the directory the file left once the directory it moved to takes its copy%s",
    async (_, edited) => {
      const made = await pendingCopy(
        edited ? "copy-handed-edited" : "copy-handed",
      );
      const { first, second } = made;
      const body = edited ? "mine, edited\n" : "mine\n";
      if (edited) {
        // In place, so the moved file keeps the identity the first directory recorded.
        writeFileSync(join(first.dir, "Note.md"), lined(2, body));
        await pushed(first);
      }
      const refused = async () => {
        const queue = await first.folder.device().queue();
        expect(queue.ok, JSON.stringify(queue)).toBe(true);
        return (queue.ok ? queue.value : []).filter(
          (write) => write.verdict === "refused",
        );
      };
      // The witness: the directory the file leaves holds its request, and the edit waits behind it.
      expect(await asking(first, made.copy)).toHaveLength(1);
      const queued = await first.folder.device().queue();
      expect(
        (queued.ok ? queued.value : []).filter(
          (write) =>
            write.kind === "update_item" && write.item_id === made.copy,
        ),
      ).toHaveLength(edited ? 1 : 0);
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      await pushed(second);
      await pushed(first);
      expect(
        await asking(first, made.copy),
        "the directory the file left still asks for the copy",
      ).toEqual([]);
      expect(await refused()).toEqual([]);
      made.stopFailing();
      for (const directory of [second, first, second, first]) {
        await pushed(directory);
      }
      expect(await refused()).toEqual([]);
      expect(settled(made).copies).toEqual([made.copy]);
      expect(made.rows.get(made.copy)?.properties.body).toBe(body);
      expect(filesIn(second)["Note.md"]).toEqual({ id: made.copy, body });
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
      expect(settled(made).removals).toEqual([]);
    },
  );

  it("goes back to the original, held, when the copy is withdrawn in the directory the file moved to", async () => {
    const made = await pendingCopy("copy-moved-withdrawn");
    const { first, second } = made;
    // The witness: the directory the file leaves holds its request for the copy.
    expect(await asking(first, made.copy)).toHaveLength(1);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    made.refuseCopies();
    await pushed(second);
    const queue = await second.folder.device().queue();
    const create = (queue.ok ? queue.value : []).find(
      (row) => row.kind === "create_item" && row.item_id === made.copy,
    );
    expect(
      create,
      "the directory the file moved to asked for no copy",
    ).toBeDefined();
    expect((await second.folder.device().withdraw(create!.id)).ok).toBe(true);
    const held = await second.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    expect(
      held.ok &&
        held.value.pull?.flagged.map((file) => [file.flag, file.reason]),
    ).toEqual([["unproven", "the conflicted copy asked for it was withdrawn"]]);
    for (const directory of [first, second, first, second]) {
      await pushed(directory);
    }
    expect(settled(made).copies).toEqual([made.copy]);
    expect(
      sentCreates(first).filter(
        (sent) => sent.conflicted_copy_of === undefined,
      ),
      "the file was made an item of its own",
    ).toEqual([]);
    expect(filesIn(second)["Note.md"]).toEqual({ id: ID, body: "mine\n" });
    expect(
      await asking(first, made.copy),
      "the directory the file left still asks for the withdrawn copy",
    ).toEqual([]);
    expect(made.rows.has(made.copy)).toBe(false);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  /** The file moves, the directory it left looks first, and the person withdraws the copy in the directory it moved to; then the server answers again. */
  async function withdrawnAfterLeftFirst(label: string) {
    const made = await pendingCopy(label);
    const { first, second } = made;
    // The witness: the directory the file leaves holds its request for the copy.
    expect(await asking(first, made.copy)).toHaveLength(1);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    await pushed(first);
    made.refuseCopies();
    await pushed(second);
    const queue = await second.folder.device().queue();
    const create = (queue.ok ? queue.value : []).find(
      (row) => row.kind === "create_item" && row.item_id === made.copy,
    );
    expect(
      create,
      "the directory the file moved to asked for no copy",
    ).toBeDefined();
    expect((await second.folder.device().withdraw(create!.id)).ok).toBe(true);
    await pushed(second);
    made.stopFailing();
    return made;
  }

  it("makes no copy the person withdrew in the directory the file moved to, when the directory it left noticed the move first", async () => {
    const made = await withdrawnAfterLeftFirst("copy-moved-left-first");
    const { first, second } = made;
    for (const directory of [first, second, first, second]) {
      await pushed(directory);
    }
    expect(made.rows.has(made.copy), "the withdrawn copy was made").toBe(false);
    expect(settled(made).copies).toEqual([made.copy]);
    expect(filesIn(second)["Note.md"]).toEqual({ id: ID, body: "mine\n" });
    expect(
      await asking(first, made.copy),
      "the directory the file left still asks for the withdrawn copy",
    ).toEqual([]);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it("at worst makes a copy the person withdrew, and loses no text, when the directory the file left sends its request before it looks again", async () => {
    const made = await withdrawnAfterLeftFirst("copy-moved-left-drained");
    const { first, second } = made;
    // A drain with no look first, as a watch's retry makes: the directory the file left cannot yet tell that the request was withdrawn elsewhere.
    const drained = await first.folder.device().drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    for (const directory of [first, second, first, second]) {
      await pushed(directory);
    }
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
    expect(settled(made).copies).toEqual([made.copy]);
    expect(filesIn(second)["Note.md"]).toEqual({ id: ID, body: "mine\n" });
    expect(await asking(first, made.copy)).toEqual([]);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it("keeps an edit queued behind the request for its copy when the copy lands before the file moves and before a pull writes the copy's id", async () => {
    const made = await pendingCopy("copy-moved-edit-queued");
    const { first, second } = made;
    // In place, so the moved file keeps the identity the first directory recorded.
    writeFileSync(join(first.dir, "Note.md"), lined(2, "mine, edited\n"));
    await pushed(first);
    // The witness: the edit waits in the queue behind the request for the copy.
    const queue = await first.folder.device().queue();
    expect(
      (queue.ok ? queue.value : []).filter(
        (write) => write.kind === "update_item" && write.item_id === made.copy,
      ),
      "the edit was not queued for the copy",
    ).toHaveLength(1);
    made.holdUpdates();
    made.stopFailing();
    // The copy lands with the body asked for, and the edit stays queued.
    const drained = await first.folder.device().drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
    // A look here that does not pull, as a watch makes before the server reads again: the file still names the original.
    expect((await first.folder.scan()).ok).toBe(true);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    const edited = () =>
      Object.values(filesIn(second)).filter(
        (file) => file.body === "mine, edited\n",
      );
    for (const directory of [second, first]) {
      await pushed(directory);
      expect(edited(), "the copy's body was written over the edit").toEqual([
        expect.objectContaining({ body: "mine, edited\n" }),
      ]);
    }
    made.openUpdates();
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    expect(edited().length, "the edit left the folder").toBeGreaterThan(0);
    expect(
      [...made.rows.values()].some(
        (row) => row.properties.body === "mine, edited\n",
      ),
      "the edit reached no item",
    ).toBe(true);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it("makes no copy the person withdrew in the directory the file moved to, when a later look of the directory it left no longer reaches the folder the file was in", async () => {
    const made = await pendingCopy("copy-moved-unreached", {
      at: "Sub/Note.md",
    });
    const { first, second } = made;
    // The witness: the directory the file leaves holds its request for the copy.
    expect(await asking(first, made.copy)).toHaveLength(1);
    renameSync(join(first.dir, "Sub", "Note.md"), join(second.dir, "Note.md"));
    await pushed(first);
    // A folder of its own now: this directory's walk passes over it, and a file bound in it is not reached.
    mkdirSync(join(first.dir, "Sub", ".marfa"));
    writeFileSync(join(first.dir, "Sub", ".marfa", "core.sqlite"), "");
    made.refuseCopies();
    await pushed(second);
    const queue = await second.folder.device().queue();
    const create = (queue.ok ? queue.value : []).find(
      (row) => row.kind === "create_item" && row.item_id === made.copy,
    );
    expect(
      create,
      "the directory the file moved to asked for no copy",
    ).toBeDefined();
    expect((await second.folder.device().withdraw(create!.id)).ok).toBe(true);
    await pushed(second);
    made.stopFailing();
    for (const directory of [first, second, first]) await pushed(directory);
    expect(made.rows.has(made.copy), "the withdrawn copy was made").toBe(false);
    expect(
      await asking(first, made.copy),
      "the directory the file left still asks for the withdrawn copy",
    ).toEqual([]);
    expect(filesIn(second)["Note.md"]).toEqual({ id: ID, body: "mine\n" });
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it.each([
    ["to a path the other directory ignores", "copy-moved-ignored", false],
    ["into a directory that then leaves the folder", "copy-moved-left", true],
  ] as const)(
    "sends the request for its copy when moved %s",
    async (_, label, leaves) => {
      const made = await pendingCopy(label, {
        settings: { ignore: ["Ignored/"] },
      });
      const { first, second } = made;
      const moved = leaves
        ? join(second.dir, "Note.md")
        : join(second.dir, "Ignored", "Note.md");
      mkdirSync(join(moved, ".."), { recursive: true });
      renameSync(join(first.dir, "Note.md"), moved);
      if (leaves) {
        const removed = await second.folder.remove();
        expect(removed.ok, JSON.stringify(removed)).toBe(true);
      } else {
        await pushed(second);
      }
      await pushed(first);
      made.stopFailing();
      for (const directory of leaves
        ? [first, first]
        : [second, first, second, first]) {
        await pushed(directory);
      }
      expect(made.rows.get(made.copy)?.properties.body, "the copy").toBe(
        "mine\n",
      );
      expect(await asking(first, made.copy)).toEqual([]);
      expect(readFileSync(moved, "utf8")).toBe(lined(2, "mine\n"));
      expect(made.rows.get(ID)?.properties.body).toBe("three\n");
      expect(settled(made).removals).toEqual([]);
    },
  );

  it("keeps its copy when moved while one folder watch runs over both directories", async (context) => {
    const made = await pendingCopy("copy-moved-watched");
    const { first, second } = made;
    const watch = first.folder.watchEvery();
    try {
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
      // The server stays busy until the directory the file moved to asks for the copy: once the request it left is answered, the move proves nothing and a second copy is right.
      await pollUntil(
        "the directory the file moved to to ask for the copy",
        async () =>
          (await asking(second, made.copy)).length > 0 ? true : undefined,
        context.signal,
      );
      made.stopFailing();
      await pollUntil(
        "the watch to write the copy's id into the moved file",
        () => {
          try {
            return filesIn(second)["Note.md"]?.id === made.copy
              ? true
              : undefined;
          } catch {
            // The watch renames the file into place as this reads it.
            return undefined;
          }
        },
        context.signal,
      );
    } finally {
      await watch.stop();
    }
    expect(settled(made).copies, "the move asked for another copy").toEqual([
      made.copy,
    ]);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
    expect(filesIn(second)["Note.md"]).toEqual({
      id: made.copy,
      body: "mine\n",
    });
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  it("keeps its copy when moved into a directory below the other directory's root", async () => {
    const made = await pendingCopy("copy-moved-below");
    const { first, second } = made;
    mkdirSync(join(second.dir, "Kept"));
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Kept", "Note.md"));
    await pushed(second);
    await pushed(first);
    made.stopFailing();
    for (const directory of [second, first, second]) await pushed(directory);
    expect(settled(made).copies, "the move asked for another copy").toEqual([
      made.copy,
    ]);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine\n");
    expect(readFileSync(join(second.dir, "Kept", "Note.md"), "utf8")).toContain(
      `marfa_id: ${made.copy}`,
    );
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });

  /** Moves the file over one the other directory holds, with the directory it left looking first when `leftFirst`, then answers the copy; checks that each copy and the replaced file are kept, and returns the copies asked for. */
  async function movedOverTheirs(label: string, leftFirst: boolean) {
    const made = await pendingCopy(label);
    const { first, second } = made;
    saveAtomically(second, "Note.md", "theirs\n");
    await pushed(second);
    const [theirs] = sentCreates(first).filter(
      (sent) => sent.conflicted_copy_of === undefined,
    );
    expect(theirs, "the other directory's file was never sent").toBeDefined();
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    for (const directory of leftFirst ? [first, second] : [second, first]) {
      await pushed(directory);
    }
    made.stopFailing();
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    const asked = settled(made).copies;
    expect(asked).toContain(made.copy);
    const held = filesIn(second);
    for (const copy of asked) {
      expect(made.rows.get(copy)?.properties.body).toBe("mine\n");
      expect(Object.values(held).filter((file) => file.id === copy)).toEqual([
        { id: copy, body: "mine\n" },
      ]);
    }
    expect(held["Note.md"]).toEqual({ id: theirs!.id, body: "theirs\n" });
    expect(made.rows.get(String(theirs!.id))?.properties.body).toBe("theirs\n");
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals, "an item went to the bin").toEqual([]);
    return asked;
  }

  it("keeps its copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it moved to looks first", async () => {
    const asked = await movedOverTheirs("copy-moved-taken", false);
    expect(asked, "the move asked for another copy").toHaveLength(1);
  });

  it("keeps its text in a second copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it left looks first", async () => {
    // The directory the file left cannot tell the moved file from a delete, so it follows `folder-files/unproven-copy-deleted`, and the other directory judges the file afresh.
    const asked = await movedOverTheirs("copy-moved-taken-left", true);
    expect(asked).toHaveLength(2);
  });

  it("keeps its copy when saved in the other directory with a type this Mac does not hold before that directory looks", async () => {
    const made = await pendingCopy("copy-moved-unsuited");
    const { first, second } = made;
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    // In place, so the moved file keeps the identity the first directory recorded.
    const unsuited = lined(2, "mine\n").replace(
      "title: Note\n",
      "title: Note\ntype: fixture.unheld\n",
    );
    writeFileSync(join(second.dir, "Note.md"), unsuited);
    for (const directory of [second, first, second, first]) {
      await pushed(directory);
    }
    writeFileSync(join(second.dir, "Note.md"), lined(2, "mine, fixed\n"));
    made.stopFailing();
    for (const directory of [second, first, second, first, second]) {
      await pushed(directory);
    }
    expect(settled(made).copies, "the move asked for another copy").toEqual([
      made.copy,
    ]);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine, fixed\n");
    expect(filesIn(second)["Note.md"]).toEqual({
      id: made.copy,
      body: "mine, fixed\n",
    });
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals).toEqual([]);
  });
});

describe("a later save from a file bound to a conflicted copy", () => {
  it("removes an edge the copy took from its original when a save of the file the pull wrote takes its line out", async () => {
    const made = await pendingCopy("copy-lines-removed", edged);
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    const written = readFileSync(join(made.first.dir, "Note.md"), "utf8");
    expect(written).toMatch(/^about: .*Other/m);
    expect(aboutEdges(made, made.copy)).toEqual([OTHER]);
    saveAtomically(
      made.first,
      "Note.md",
      written.replace(/^about: .*\n/m, "").replace("mine\n", "mine, more\n"),
    );
    await pushed(made.first);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
    expect(aboutEdges(made, made.copy)).toEqual([]);
    expect(aboutEdges(made, ID), "the original's edge was removed").toEqual([
      OTHER,
    ]);
  });

  it.each(moments)(
    "keeps the edges a copy took from its original on a save of a buffer read before the copy was asked for, from a file left %s",
    async (when, before) => {
      const made = await pendingCopy(labelled("copy-lines-kept", when), edged);
      await before(made);
      made.stopFailing();
      for (const directory of [made.first, made.first]) await pushed(directory);
      // The witness: the pull wrote the line of the edge the copy took, which a save of this file would take out.
      expect(readFileSync(join(made.first.dir, "Note.md"), "utf8")).toMatch(
        /^about: .*Other/m,
      );
      expect(aboutEdges(made, made.copy)).toEqual([OTHER]);
      await savedFromOldBuffer(made, made.first);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
      const after = settled(made);
      expect(after.copies).toEqual([made.copy]);
      expect(after.removals).toEqual([]);
      expect(aboutEdges(made, made.copy)).toEqual([OTHER]);
    },
  );

  it("keeps an edge another client gave the copy after the pull wrote its id, on a save of a buffer read before the copy was asked for", async () => {
    const LATER = "01a00000-0000-7000-8000-0000000c0003";
    const made = await pendingCopy("copy-lines-later", {
      ...edged,
      others: [
        ...edged.others!,
        { id: LATER, properties: { title: "Later", body: "" } },
      ],
    });
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    expect(filesIn(made.first)["Note.md"]?.id).toBe(made.copy);
    made.edges.create({
      id: "01a00000-0000-7000-8000-0000000c0e05",
      from_id: made.copy,
      to_id: LATER,
      edge_type: "about",
    });
    await pushed(made.first);
    // The witness: the pull wrote the later edge's line, which the old buffer lacks.
    expect(readFileSync(join(made.first.dir, "Note.md"), "utf8")).toMatch(
      /Later/,
    );
    await savedFromOldBuffer(made, made.first);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
    expect(settled(made).removals).toEqual([]);
    expect(aboutEdges(made, made.copy).sort()).toEqual([OTHER, LATER].sort());
  });

  it("keeps an edge a save naming the original made on the copy, on a later save of an earlier buffer naming the original", async () => {
    const LATER = "01a00000-0000-7000-8000-0000000c0003";
    const made = await pendingCopy("copy-lines-saved", {
      ...edged,
      others: [
        ...edged.others!,
        { id: LATER, properties: { title: "Later", body: "" } },
      ],
    });
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    expect(filesIn(made.first)["Note.md"]?.id).toBe(made.copy);
    for (const directory of [made.first, made.first, made.first])
      await pushed(directory);
    // A buffer naming the original adds a line.
    saveAtomically(
      made.first,
      "Note.md",
      lined(2, "mine, added\n").replace(
        "title: Note\n",
        `title: Note\nabout: ["[[${LATER}]]"]\n`,
      ),
    );
    await pushed(made.first);
    // The witness: the save made the edge.
    expect(aboutEdges(made, made.copy)).toContain(LATER);
    // An earlier buffer naming the original, read before that save, lacks the line.
    saveAtomically(made.first, "Note.md", lined(2, "mine, earlier\n"));
    await pushed(made.first);
    expect(
      settled(made).removals.filter((sent) => sent.includes("/edges/")),
    ).toEqual([]);
    expect(aboutEdges(made, made.copy)).toContain(LATER);
  });

  it("gives a conflicted copy no edge another client removed from it, on a later save of a buffer naming the original that still shows its line", async () => {
    const LATER = "01a00000-0000-7000-8000-0000000c0003";
    const made = await pendingCopy("copy-lines-removed", {
      others: [{ id: LATER, properties: { title: "Later", body: "" } }],
    });
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    expect(filesIn(made.first)["Note.md"]?.id).toBe(made.copy);
    const linked = (body: string) =>
      lined(2, body).replace(
        "title: Note\n",
        `title: Note\nabout: ["[[${LATER}]]"]\n`,
      );
    // A buffer naming the original adds the line; the witness that such a save makes the edge.
    saveAtomically(made.first, "Note.md", linked("mine, linked\n"));
    await pushed(made.first);
    expect(aboutEdges(made, made.copy)).toEqual([LATER]);
    for (const directory of [made.first, made.first]) await pushed(directory);
    expect(readFileSync(join(made.first.dir, "Note.md"), "utf8")).toContain(
      made.copy,
    );
    const given = [...made.edges.edges.values()].find(
      (edge) => edge.from_id === made.copy && edge.to_id === LATER,
    );
    made.edges.remove(given!.id);
    await pushed(made.first);
    const pulled = readFileSync(join(made.first.dir, "Note.md"), "utf8");
    expect(
      pulled,
      "the pull took the line out of the copy's file",
    ).not.toContain(LATER);
    const mark = made.first.server.requests.length;
    saveAtomically(made.first, "Note.md", linked("mine, linked, more\n"));
    const result = await made.first.folder.push();
    expect(result.ok, JSON.stringify(result)).toBe(true);
    expect(made.rows.get(made.copy)?.properties.body).toBe(
      "mine, linked, more\n",
    );
    expect(
      made.first.server.requests
        .slice(mark)
        .filter(
          (request) =>
            request.method === "POST" &&
            request.pathname.startsWith("/edges") &&
            request.body.includes(LATER),
        ),
      "the old buffer made again an edge another client removed from the copy",
    ).toEqual([]);
    expect(aboutEdges(made, made.copy)).toEqual([]);
    expect(JSON.stringify(result)).toMatch(/about \[\[Later\]\] not made/);
  });

  it("removes the copy's link to its original when a save of the file the pull wrote takes its line out", async () => {
    const made = await pendingCopy("copy-link-removed");
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    const written = readFileSync(join(made.first.dir, "Note.md"), "utf8");
    expect(written).toContain(`derived-from: ["[[${ID}]]"]`);
    saveAtomically(
      made.first,
      "Note.md",
      written
        .replace(/^derived-from: .*\n/m, "")
        .replace("mine\n", "mine, more\n"),
    );
    await pushed(made.first);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
    expect(settled(made).removals).toEqual([
      expect.stringContaining('"edge_type":"derived-from"'),
    ]);
  });

  it.each(moments)(
    "keeps the copy's link to its original on a save of a buffer read before the copy was asked for, from a file left %s",
    async (when, before) => {
      const made = await pendingCopy(labelled("copy-link-kept", when));
      await before(made);
      made.stopFailing();
      for (const directory of [made.first, made.first]) await pushed(directory);
      // The witness: the pull wrote the link's line, which a save of this file would take out.
      expect(readFileSync(join(made.first.dir, "Note.md"), "utf8")).toContain(
        `derived-from: ["[[${ID}]]"]`,
      );
      await savedFromOldBuffer(made, made.first);
      expect(made.rows.get(made.copy)?.properties.body).toBe("mine, more\n");
      const after = settled(made);
      expect(after.copies).toEqual([made.copy]);
      expect(after.originalEdits, "the original was edited").toEqual([]);
      expect(after.removals).toEqual([]);
    },
  );

  it("keeps the copy's conflicted-copy tag on a later save of a buffer naming the original at the copy's version", async () => {
    const made = await pendingCopy("copy-tag-kept");
    made.stopFailing();
    for (const directory of [made.first, made.first]) await pushed(directory);
    expect(filesIn(made.first)["Note.md"]?.id).toBe(made.copy);
    expect(made.rows.get(made.copy)?.tags).toContain("conflicted-copy");
    // The editor never reloaded: its buffer still names the original at version 2.
    saveAtomically(made.first, "Note.md", lined(2, "mine, more\n"));
    await pushed(made.first);
    expect(
      made.rows.get(made.copy)?.version,
      "the copy's version equals the buffer's line",
    ).toBe(2);
    saveAtomically(made.first, "Note.md", lined(2, "mine, again\n"));
    await pushed(made.first);
    expect(made.rows.get(made.copy)?.properties.body).toBe("mine, again\n");
    expect(
      settled(made).removals,
      "a buffer that never showed the copy's tag removed it",
    ).toEqual([]);
    expect(made.rows.get(made.copy)?.tags).toContain("conflicted-copy");
    // The witness: a save of the file a pull wrote for the copy, which shows the tag, takes it out.
    await pushed(made.first);
    const written = readFileSync(join(made.first.dir, "Note.md"), "utf8");
    expect(written).toContain(`marfa_id: ${made.copy}`);
    expect(written).toMatch(/^tags: .*conflicted-copy.*$/m);
    saveAtomically(
      made.first,
      "Note.md",
      written
        .replace(/^tags: .*\n/m, "")
        .replace("mine, again\n", "mine, last\n"),
    );
    await pushed(made.first);
    expect(settled(made).removals).toEqual([
      expect.stringContaining(`/items/${made.copy}/tags/conflicted-copy`),
    ]);
  });
});
