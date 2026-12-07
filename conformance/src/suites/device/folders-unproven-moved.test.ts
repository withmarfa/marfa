import { mkdirSync, readFileSync, renameSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { refusal } from "../../device/marfa-answers.js";
import type { DoorItem } from "../../device/folder-door.js";
import type { FolderHarness } from "./harness.js";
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

/** A directory whose file is bound to a conflicted copy the server answers 503 until `stopFailing` or refuses after `refuseCopies`, and a second directory of the folder on this Mac. */
async function pendingCopy(label: string) {
  let answering: "busy" | "refused" | "open" = "busy";
  let held: Map<string, DoorItem> | undefined;
  const made = await restored(label, lined(2, "mine\n"), {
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
  it.each(moments)(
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

  it("keeps the copy asked for and not yet sent when the directory the file left notices the move first", async () => {
    const made = await restored("copy-moved-unsent", lined(2, "mine\n"));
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
      await anotherDirectory(first, "copy-moved-unsent-b", { sameMac: true }),
    );
    expect((await second.folder.hydrate()).ok).toBe(true);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    expect((await first.folder.scan()).ok).toBe(true);
    for (const directory of [second, first, second]) await pushed(directory);
    expect([
      ...new Set(copies(first).map((asked) => String(asked.id))),
    ]).toEqual([copy]);
    expect(made.rows.get(copy)?.properties.body).toBe("mine\n");
    expect(filesIn(second)["Note.md"]).toEqual({ id: copy, body: "mine\n" });
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
  });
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

  it("keeps its copy when moved while one folder watch runs over both directories", async (context) => {
    const made = await pendingCopy("copy-moved-watched");
    const { first, second } = made;
    const watch = first.folder.watchEvery();
    try {
      renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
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

  it("keeps its copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds", async () => {
    const made = await pendingCopy("copy-moved-taken");
    const { first, second } = made;
    saveAtomically(second, "Note.md", "theirs\n");
    await pushed(second);
    const [theirs] = sentCreates(first).filter(
      (sent) => sent.conflicted_copy_of === undefined,
    );
    expect(theirs, "the other directory's file was never sent").toBeDefined();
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
    const held = filesIn(second);
    expect(Object.values(held).filter((file) => file.id === made.copy)).toEqual(
      [{ id: made.copy, body: "mine\n" }],
    );
    expect(held["Note.md"]).toEqual({ id: theirs!.id, body: "theirs\n" });
    expect(made.rows.get(String(theirs!.id))?.properties.body).toBe("theirs\n");
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    expect(settled(made).removals, "an item went to the bin").toEqual([]);
  });
});

describe("a later save from a file bound to a conflicted copy", () => {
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
});
