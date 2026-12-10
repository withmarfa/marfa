import { execFile } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { promisify } from "node:util";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  copyItemEvent,
  copyLiveReplay,
  copyReplay,
  wireItem,
} from "../../device/marfa-answers.js";
import type { FolderDoor } from "../../device/folder-door.js";
import { keychainEnv } from "../../utils/keychain.js";
import { openBindingFolder } from "./binding-folders.shared.js";
import { folderHarness, requireBinary, type FolderHarness } from "./harness.js";
import {
  checkedThenCaught,
  EdgeDoor,
  isContentWrite,
  read,
  scriptFolderWrites,
  sentUpdates,
} from "./folders.shared.js";
import { Gate, withFault } from "../../utils/device-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";

const execute = promisify(execFile);

const started: FolderHarness[] = [];
afterEach(async () => {
  for (const made of started.splice(0)) await made.stop();
});

const note = (n: number) => ({
  id: `01a00000-0000-7000-8000-00000000090${String(n)}`,
  properties: { title: `Note ${String(n)}`, body: `body ${String(n)}\n` },
});

interface Made {
  harness: FolderHarness;
  edges: EdgeDoor;
  door: ReturnType<typeof scriptFolderWrites>;
}

async function unmatchedFolder(label: string, count = 3): Promise<Made> {
  const items = Array.from({ length: count }, (_, at) => note(at + 1));
  const harness = await folderHarness(label, {
    items: { "core.note": items.map((item) => ({ item })) },
    events: [
      ...checkedThenCaught(
        copyReplay(
          String(count + 1),
          items.map((item, at) =>
            copyItemEvent(
              String(at + 2),
              "item.updated",
              wireItem({ ...item, type: "core.bookmark", version: 2 }),
            ),
          ),
        ),
      ),
      copyLiveReplay(String(count + 1), []),
    ],
  });
  started.push(harness);
  const edges = new EdgeDoor();
  const door = scriptFolderWrites(harness, {
    edges,
    door: (made: FolderDoor) => {
      for (const item of items) {
        made.rows.set(item.id, {
          properties: item.properties,
          type: "core.bookmark",
          source_id: null,
          version: 2,
        });
      }
    },
  });
  const pulled = await harness.folder.pull();
  expect(pulled.ok && pulled.value.written, JSON.stringify(pulled)).toBe(count);
  const pushed = await harness.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  expect(
    pushed.ok && pushed.value.pull?.unmatched,
    "the retype did not leave the files unmatched, so nothing below is about them",
  ).toBe(count);
  return { harness, edges, door };
}

function placedPaths(edges: EdgeDoor): string[] {
  return [...edges.edges.values()]
    .filter((edge) => edge.edge_type === "in-folder")
    .map((edge) => String((edge.properties as Record<string, unknown>).path))
    .sort();
}

function files(made: FolderHarness): string[] {
  return readdirSync(made.dir)
    .filter((name) => name !== ".marfa")
    .sort();
}

async function atTerminal(
  made: FolderHarness,
  answer: string,
  between: Array<["delete", string] | ["append", string, string]> = [],
): Promise<{ output: string }> {
  const script = String.raw`
import errno, json, os, pty, select, signal, sys, time
answer = sys.argv[1]
actions = json.loads(sys.argv[2])
pid, master = pty.fork()
if pid == 0:
    os.execv(sys.argv[3], sys.argv[3:])
output = b""
answered = False
finished = False
try:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if not select.select([master], [], [], 0.1)[0]:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        output += chunk
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        if not answered and b"Remove them? [y/N]" in output:
            for action in actions:
                if action[0] == "delete":
                    os.remove(action[1])
                else:
                    with open(action[1], "a") as handle:
                        handle.write(action[2])
            os.write(master, (answer + "\n").encode())
            answered = True
    else:
        raise RuntimeError("terminal command did not finish")
    _, status = os.waitpid(pid, 0)
    finished = True
    sys.exit(os.waitstatus_to_exitcode(status))
finally:
    if not finished:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    os.close(master)
`;
  const actions = between.map((action) =>
    action[0] === "delete"
      ? ["delete", join(made.dir, action[1])]
      : ["append", join(made.dir, action[1]), action[2]],
  );
  const { stdout } = await execute(
    "python3",
    [
      "-I",
      "-c",
      script,
      answer,
      JSON.stringify(actions),
      requireBinary(),
      "folders",
      "unmatched",
      made.dir,
      "--remove",
    ],
    {
      env: {
        ...process.env,
        ...keychainEnv(),
        MARFA_FOLDER_REGISTRY: made.registry,
      },
    },
  );
  return { output: stdout };
}

async function stoppedBeforeTakeAway(
  made: FolderHarness,
  name = "Note 1",
): Promise<void> {
  await expect(
    withFault(`crash-before-take-away=${name}.md`, () =>
      made.folder.removeUnmatched({ yes: true }),
    ),
    "the removal did not stop where the fault asks, so nothing below is about a stopped one",
  ).rejects.toThrow(new RegExp(`crashing at .*${name}\\.md`));
}

function aside(): string {
  return tempFolder("unmatched-aside-");
}

async function itemWrites(
  made: FolderHarness,
): Promise<Array<{ kind: string; item_id: string | null }>> {
  const queue = await made.folder.device().queue();
  expect(queue.ok, JSON.stringify(queue)).toBe(true);
  if (!queue.ok) return [];
  return queue.value
    .filter((row) =>
      ["create_item", "update_item", "delete_item"].includes(row.kind),
    )
    .map((row) => ({ kind: row.kind, item_id: row.item_id }));
}

async function boundUnmatched(
  made: FolderHarness,
): Promise<Array<[string, string | undefined]>> {
  const listed = await made.folder.unmatched();
  expect(listed.ok, JSON.stringify(listed)).toBe(true);
  if (!listed.ok) return [];
  return listed.value.unmatched.map((file) => [file.path, file.item_id]);
}

async function removingIn(
  made: FolderHarness,
): Promise<
  Array<{ path: string; item_id: string | null; reason: string | null }>
> {
  const status = await made.folder.status();
  expect(status.ok, JSON.stringify(status)).toBe(true);
  if (!status.ok) return [];
  return status.value.files
    .filter((file) => file.flag === "removing")
    .map((file) => ({
      path: file.path,
      item_id: file.item_id ?? null,
      reason: file.reason ?? null,
    }));
}

async function unmatchedLive(
  label: string,
): Promise<Made & { change: (id: string, body: string) => void }> {
  const items = [note(1), note(2)];
  const edges = new EdgeDoor();
  const harness = await folderHarness(label, {
    items: { "core.note": items.map((item) => ({ item })) },
    events: [edges.stream()],
  });
  started.push(harness);
  let made: FolderDoor | undefined;
  const door = scriptFolderWrites(harness, {
    edges,
    door: (opened: FolderDoor) => (made = opened),
  });
  const pulled = await harness.folder.pull();
  expect(pulled.ok && pulled.value.written, JSON.stringify(pulled)).toBe(2);
  for (const item of items) {
    edges.logItem(
      "item.updated",
      made!.update(item.id, {
        type: "core.bookmark",
        retype: true,
        version: 1,
      }),
    );
  }
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const pushed = await harness.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  expect(
    pushed.ok && pushed.value.pull?.unmatched,
    "the retype did not leave the files unmatched, so nothing below is about them",
  ).toBe(2);
  const change = (id: string, body: string) => {
    const version = made!.rows.get(id)!.version;
    edges.logItem(
      "item.updated",
      made!.update(id, { properties: { body }, version }),
    );
  };
  return { harness, edges, door, change };
}

/** Holds a removal at each file once its record is written, and runs `meanwhile` for the files named. */
async function removedWhile(
  made: FolderHarness,
  meanwhile: Array<() => void>,
): Promise<Awaited<ReturnType<FolderHarness["folder"]["removeUnmatched"]>>> {
  const gate = new Gate(aside(), "gate-folder-take-away-recorded");
  const removing = withFault(`${gate.fault}=${gate.path}`, () =>
    made.folder.removeUnmatched({ yes: true }),
  );
  for (const [at, change] of meanwhile.entries()) {
    await vi.waitFor(() => expect(gate.reached()).toBe(at + 1), {
      timeout: 15_000,
      interval: 50,
    });
    change();
    gate.release(at + 1);
  }
  gate.release("all");
  return removing;
}

function renamedOver(made: FolderHarness, name: string, text: string): void {
  writeFileSync(join(made.dir, `${name}.saved`), text);
  renameSync(join(made.dir, `${name}.saved`), join(made.dir, name));
}

describe("a folder's unmatched files", () => {
  it("lists them, and says which removing would keep", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-list");
    appendFileSync(join(made.dir, "Note 3.md"), "changed and scanned\n");
    expect((await made.folder.scan()).ok).toBe(true);
    appendFileSync(join(made.dir, "Note 2.md"), "changed by hand\n");
    const bytes = files(made).map((name) => read(made, name));

    const listed = await made.folder.unmatched();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    expect(listed.value.unmatched.map((file) => file.path)).toEqual([
      "Note 1.md",
      "Note 2.md",
      "Note 3.md",
    ]);
    expect(listed.value.unmatched.map((file) => file.item_id)).toEqual([
      note(1).id,
      note(2).id,
      note(3).id,
    ]);
    const [removable, changed, waiting] = listed.value.unmatched;
    expect(
      removable?.kept,
      "a file the folder wrote and nothing waits on was reported as one removal would keep",
    ).toBeUndefined();
    expect(changed?.kept).toMatch(/differ from what the folder wrote/);
    expect(waiting?.kept).toMatch(/waits to be sent/);

    expect(
      files(made).map((name) => read(made, name)),
      "listing changed a file",
    ).toEqual(bytes);
    const status = await made.folder.status();
    expect(status.ok && status.value.files.map((file) => file.status)).toEqual([
      "unmatched",
      "waiting",
      "waiting",
    ]);
  });

  it("lists beside a running watch, which holds the folder", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-list-watch");
    const watched = made.folder.watch();
    try {
      await new Promise((resolve) => setTimeout(resolve, 750));
      expect(watched.running()).toBe(true);
      const listed = await made.folder.unmatched();
      expect(listed.ok, JSON.stringify(listed)).toBe(true);
      expect(listed.ok && listed.value.unmatched).toHaveLength(3);
    } finally {
      await watched.stop();
    }
  });

  it("removes the files it may with --yes, ends their placements, and keeps the rest and says why", async () => {
    const {
      harness: made,
      edges,
      door,
    } = await unmatchedFolder("unmatched-yes");
    appendFileSync(join(made.dir, "Note 3.md"), "changed and scanned\n");
    expect((await made.folder.scan()).ok).toBe(true);
    appendFileSync(join(made.dir, "Note 2.md"), "changed by hand\n");
    const kept = [read(made, "Note 2.md"), read(made, "Note 3.md")];
    expect(placedPaths(edges)).toEqual(["Note 1.md", "Note 2.md", "Note 3.md"]);

    const removed = await made.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.declined).toBe(false);
    expect(removed.value.removed.map((file) => file.path)).toEqual([
      "Note 1.md",
    ]);
    expect(removed.value.ended).toBe(1);
    expect(
      existsSync(join(made.dir, "Note 1.md")),
      "the unmatched file the folder wrote was not removed",
    ).toBe(false);
    expect(
      [read(made, "Note 2.md"), read(made, "Note 3.md")],
      "a file the person changed was touched",
    ).toEqual(kept);
    expect(removed.value.kept.map((file) => file.path).sort()).toEqual([
      "Note 2.md",
      "Note 3.md",
    ]);
    for (const file of removed.value.kept) {
      expect(
        file.kept,
        `${file.path} was kept without saying why`,
      ).toBeTruthy();
    }

    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      placedPaths(edges),
      "the removed file's placement stayed on the server, or the kept files' ended",
    ).toEqual(["Note 2.md", "Note 3.md"]);
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
    expect(sentUpdates(made).map((sent) => sent.id)).not.toContain(note(1).id);
    expect(
      existsSync(join(made.dir, "Note 1.md")),
      "the next push wrote the removed file again",
    ).toBe(false);
    const listed = await made.folder.unmatched();
    expect(
      listed.ok && listed.value.unmatched.map((file) => file.path),
    ).toEqual(["Note 2.md", "Note 3.md"]);
  });

  it("keeps a file as the folder wrote it while a write to its item waits to be sent, and removes it once sent", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-waiting", 2);
    const tagged = await made.folder
      .device()
      .addTag(note(1).id, "queued-elsewhere");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);
    const bytes = read(made, "Note 1.md");

    const listed = await made.folder.unmatched();
    expect(listed.ok && listed.value.unmatched[0]?.kept).toMatch(
      /waits to be sent/,
    );
    const removed = await made.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.removed.map((file) => file.path)).toEqual([
      "Note 2.md",
    ]);
    expect(removed.value.kept.map((file) => file.path)).toEqual(["Note 1.md"]);
    expect(
      read(made, "Note 1.md"),
      "the file of an item with a write waiting was removed or changed",
    ).toBe(bytes);

    // The witness: once the write is sent, nothing waits and the same file goes.
    expect((await made.folder.device().drain()).ok).toBe(true);
    const later = await made.folder.removeUnmatched({ yes: true });
    expect(later.ok && later.value.removed.map((file) => file.path)).toEqual([
      "Note 1.md",
    ]);
  });

  it("refuses to remove anything without a terminal and without --yes", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-no-terminal");
    const writes = made.server.requests.filter(isContentWrite).length;
    const refused = await made.folder.removeUnmatched();
    expect(refused.ok).toBe(false);
    if (refused.ok) return;
    expect(refused.refusal.code).toBe("usage");
    expect(files(made)).toEqual(["Note 1.md", "Note 2.md", "Note 3.md"]);
    const queue = await made.folder.device().queue();
    expect(
      queue.ok && queue.value.filter((row) => row.kind === "delete_edge"),
      "a refused removal queued the end of a placement",
    ).toEqual([]);
    expect(made.server.requests.filter(isContentWrite)).toHaveLength(writes);

    // The witness: the same folder with --yes removes them.
    const removed = await made.folder.removeUnmatched({ yes: true });
    expect(removed.ok && removed.value.removed).toHaveLength(3);
    expect(files(made)).toEqual([]);
  });

  it.each(["yes", "Y", "no"])(
    "asks at a terminal before removing, and obeys %s",
    async (answer) => {
      const { harness: made } = await unmatchedFolder(
        `unmatched-terminal-${answer}`,
        2,
      );
      const { output } = await atTerminal(made, answer);
      expect(output).toContain("Remove them? [y/N]");
      expect(output).toContain("Note 1.md");
      if (answer !== "no") {
        expect(files(made)).toEqual([]);
        expect(output).toContain("2 file(s) removed");
      } else {
        expect(
          files(made),
          "a file was removed after the answer was no",
        ).toEqual(["Note 1.md", "Note 2.md"]);
        expect(output).toContain("nothing was removed");
      }
    },
  );

  it("goes on with the rest where a file was deleted or changed by hand while it asked", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-race", 4);
    const { output } = await atTerminal(made, "y", [
      ["delete", "Note 2.md"],
      ["append", "Note 3.md", "changed while it asked\n"],
    ]);
    expect(output).toContain("2 file(s) removed");
    expect(output).toContain("Note 2.md is kept");
    expect(output).toContain("Note 3.md is kept");
    expect(
      files(made),
      "the files left alone were not exactly the one changed by hand",
    ).toEqual(["Note 3.md"]);
    expect(read(made, "Note 3.md")).toContain("changed while it asked");
  });

  it("keeps a file saved just as its removal reached it, and the next push places it again", async () => {
    const { harness: made, edges } = await unmatchedFolder(
      "unmatched-last-look",
      2,
    );
    const removed = await withFault("save-before-last-look", () =>
      made.folder.removeUnmatched({ yes: true }),
    );
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.removed).toEqual([]);
    expect(removed.value.ended).toBe(0);
    expect(removed.value.kept.map((file) => file.path)).toEqual([
      "Note 1.md",
      "Note 2.md",
    ]);
    expect(
      [read(made, "Note 1.md"), read(made, "Note 2.md")],
      "a file the person saved as it was being removed was taken away",
    ).toEqual([
      expect.stringContaining("saved meanwhile"),
      expect.stringContaining("saved meanwhile"),
    ]);

    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      placedPaths(edges),
      "a file kept with the person's save in it lost its item's placement",
    ).toEqual(["Note 1.md", "Note 2.md"]);
  });

  it.each([
    "crash-before-take-away",
    "crash-after-withdraw",
    "crash-after-take-away",
  ])(
    "never deletes the item of a file whose removal stopped at %s, as it does one deleted by hand",
    async (point) => {
      const { harness: made, door } = await unmatchedFolder(
        `unmatched-stopped-${point}`,
        2,
      );
      await expect(
        withFault(`${point}=Note 1.md`, () =>
          made.folder.removeUnmatched({ yes: true }),
        ),
        "the removal did not stop where the fault asks, so nothing below is about a stopped one",
      ).rejects.toThrow(/crashing at .*Note 1\.md/);
      // The witness: the same folder sends a delete for a file a person deleted.
      rmSync(join(made.dir, "Note 2.md"));
      const graceStarted = Date.now();
      await vi.waitFor(
        async () => {
          expect((await made.folder.scan()).ok).toBe(true);
          const queue = await made.folder.device().queue();
          expect(queue.ok).toBe(true);
          if (!queue.ok) return;
          const deleted = queue.value
            .filter((row) => row.kind === "delete_item")
            .map((row) => row.item_id);
          expect(
            (Date.now() - graceStarted) / 1000,
            "the rename grace has not run out, so a missing file would not be a delete yet",
          ).toBeGreaterThan(6);
          expect(deleted).toEqual([note(2).id]);
        },
        { timeout: 25_000, interval: 1_000 },
      );
      const pushed = await made.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
      expect(sentUpdates(made).map((sent) => sent.id)).not.toContain(
        note(1).id,
      );
    },
  );

  it("never deletes the item of a file whose removal failed after the file left its path, as it does one deleted by hand", async () => {
    const { harness: made, door } = await unmatchedFolder(
      "unmatched-failed-aside",
      2,
    );
    // Kept by the removal, so it stays bound for the witness below.
    appendFileSync(join(made.dir, "Note 2.md"), "changed by hand\n");
    const removed = await withFault("withdraw-look-refused=Note 1.md", () =>
      made.folder.removeUnmatched({ yes: true }),
    );
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(
      removed.value.kept.map((file) => file.path).sort(),
      "the removal did not fail where the fault asks, so nothing below is about a failed one",
    ).toEqual(["Note 1.md", "Note 2.md"]);
    expect(existsSync(join(made.dir, "Note 1.md"))).toBe(false);
    // The witness: the same folder sends a delete for a file a person deleted.
    rmSync(join(made.dir, "Note 2.md"));
    const graceStarted = Date.now();
    await vi.waitFor(
      async () => {
        expect((await made.folder.scan()).ok).toBe(true);
        const queue = await made.folder.device().queue();
        expect(queue.ok).toBe(true);
        if (!queue.ok) return;
        const deleted = queue.value
          .filter((row) => row.kind === "delete_item")
          .map((row) => row.item_id);
        expect(
          (Date.now() - graceStarted) / 1000,
          "the rename grace has not run out, so a missing file would not be a delete yet",
        ).toBeGreaterThan(6);
        expect(deleted).toEqual([note(2).id]);
      },
      { timeout: 25_000, interval: 1_000 },
    );
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
  });

  it("holds the binding of a file whose removal stopped where another file took its path, and never deletes its item", async () => {
    const { harness: made, door } = await unmatchedFolder(
      "unmatched-stopped-replaced",
      2,
    );
    await expect(
      withFault("crash-before-take-away=Note 1.md", () =>
        made.folder.removeUnmatched({ yes: true }),
      ),
      "the removal did not stop where the fault asks, so nothing below is about a stopped one",
    ).rejects.toThrow(/crashing at .*Note 1\.md/);
    rmSync(join(made.dir, "Note 1.md"));
    writeFileSync(join(made.dir, "Note 1.md"), "another file\n");
    // The witness: the same folder sends a delete for a file a person deleted.
    rmSync(join(made.dir, "Note 2.md"));
    const graceStarted = Date.now();
    await vi.waitFor(
      async () => {
        expect((await made.folder.scan()).ok).toBe(true);
        const queue = await made.folder.device().queue();
        expect(queue.ok).toBe(true);
        if (!queue.ok) return;
        expect(
          (Date.now() - graceStarted) / 1000,
          "the rename grace has not run out, so a missing file would not be a delete yet",
        ).toBeGreaterThan(6);
        expect(
          queue.value
            .filter((row) => row.kind === "delete_item")
            .map((row) => row.item_id),
        ).toEqual([note(2).id]);
      },
      { timeout: 25_000, interval: 1_000 },
    );
    const status = await made.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    expect(
      status.value.files.filter((file) => file.path === "Note 1.md"),
    ).toEqual([
      expect.objectContaining({
        item_id: note(1).id,
        status: "held",
        flag: "removing",
        reason: expect.stringMatching(/another file is at its path/),
      }),
    ]);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
  });

  // The witness that another file stays held is `holds the binding of a file whose removal stopped where another file took its path, and never deletes its item`.
  it("sends an edit made in place to a file whose removal stopped before it took the file, and keeps its binding", async () => {
    const { harness: made } = await unmatchedFolder(
      "unmatched-stopped-edited",
      2,
    );
    await stoppedBeforeTakeAway(made);
    appendFileSync(join(made.dir, "Note 1.md"), "edited in place\n");

    expect((await made.folder.scan()).ok).toBe(true);

    if (statSync(join(made.dir, "Note 1.md")).birthtimeMs <= 0) {
      // With no birth time a reused inode cannot be told from the same file.
      expect(await removingIn(made)).toEqual([
        {
          path: "Note 1.md",
          item_id: note(1).id,
          reason: expect.stringMatching(
            /^Marfa cannot tell whether the file at its path is the one it was removing/,
          ),
        },
      ]);
      expect(await itemWrites(made)).toEqual([]);
      return;
    }
    expect(await removingIn(made)).toEqual([]);
    expect(await boundUnmatched(made)).toContainEqual([
      "Note 1.md",
      note(1).id,
    ]);
    expect(await itemWrites(made)).toEqual([
      { kind: "update_item", item_id: note(1).id },
    ]);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(JSON.stringify(sentUpdates(made))).toContain("edited in place");
  });

  it("settles a stopped removal before it reads the folder's files, so it never sends a file that held the path as it read", async () => {
    const { harness: made, door } = await unmatchedFolder(
      "unmatched-stopped-settled-first",
      2,
    );
    await stoppedBeforeTakeAway(made);
    const away = aside();
    renameSync(join(made.dir, "Note 1.md"), join(away, "Note 1.md"));
    writeFileSync(join(made.dir, "Note 1.md"), "replacement text\n");
    const gate = new Gate(aside(), "gate-folder-scan-read");
    const scanning = withFault(`${gate.fault}=${gate.path}`, () =>
      made.folder.scan(),
    );
    await vi.waitFor(() => expect(gate.reached()).toBe(1), {
      timeout: 15_000,
      interval: 50,
    });
    renameSync(join(away, "Note 1.md"), join(made.dir, "Note 1.md"));
    gate.release("all");
    const scanned = await scanning;
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await itemWrites(made)).toEqual([]);
    expect(await removingIn(made)).toEqual([]);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(JSON.stringify(sentUpdates(made))).not.toContain("replacement text");
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
    // The witness: an edit of the same file, once settled, is sent.
    appendFileSync(join(made.dir, "Note 1.md"), "edited after\n");
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await itemWrites(made)).toEqual([
      { kind: "update_item", item_id: note(1).id },
    ]);
  });

  it("follows a file whose removal stopped to the path it was moved to in the folder, and never creates or deletes an item", async () => {
    const { harness: made } = await unmatchedFolder(
      "unmatched-stopped-moved-inside",
      2,
    );
    await stoppedBeforeTakeAway(made);
    mkdirSync(join(made.dir, "Moved"));
    renameSync(
      join(made.dir, "Note 1.md"),
      join(made.dir, "Moved", "Note 1.md"),
    );
    expect((await made.folder.scan()).ok).toBe(true);
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await itemWrites(made)).toEqual([]);
    expect(await removingIn(made)).toEqual([]);
    const listed = await made.folder.unmatched();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    expect(
      listed.value.unmatched.map((file) => [file.path, file.item_id]),
    ).toContainEqual(["Moved/Note 1.md", note(1).id]);
  });

  it("holds the binding of a file whose removal stopped and that left its path while a directory cannot be read, until it can tell", async () => {
    const { harness: made } = await unmatchedFolder(
      "unmatched-stopped-unwalked",
      2,
    );
    const locked = join(made.dir, "Locked");
    mkdirSync(locked);
    await stoppedBeforeTakeAway(made);
    const away = aside();
    renameSync(join(made.dir, "Note 1.md"), join(away, "Note 1.md"));
    chmodSync(locked, 0o000);
    try {
      expect((await made.folder.scan()).ok).toBe(true);
      expect(await removingIn(made)).toEqual([
        {
          path: "Note 1.md",
          item_id: note(1).id,
          reason: expect.stringMatching(/has not yet read every directory/),
        },
      ]);
      expect(await boundUnmatched(made)).toContainEqual([
        "Note 1.md",
        note(1).id,
      ]);
    } finally {
      chmodSync(locked, 0o700);
    }
    renameSync(join(away, "Note 1.md"), join(made.dir, "Note 1.md"));
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await removingIn(made)).toEqual([]);
    expect(await itemWrites(made)).toEqual([]);
    expect(await boundUnmatched(made)).toContainEqual([
      "Note 1.md",
      note(1).id,
    ]);
    // The witness: with every directory readable, the same stop and move end the binding (Note 1 waits on its ended placement, so the stop reaches Note 2).
    expect(await boundUnmatched(made)).toContainEqual([
      "Note 2.md",
      note(2).id,
    ]);
    await stoppedBeforeTakeAway(made, "Note 2");
    renameSync(join(made.dir, "Note 2.md"), join(away, "Note 2.md"));
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await boundUnmatched(made)).not.toContainEqual([
      "Note 2.md",
      note(2).id,
    ]);
  });

  it("settles a stopped removal whose record it cannot read once a scan that reads every directory finds its path empty, and never deletes its item", async () => {
    const { harness: made, door } = await unmatchedFolder(
      "unmatched-stopped-unread-record",
      2,
    );
    await stoppedBeforeTakeAway(made);
    const db = new DatabaseSync(join(made.dir, ".marfa", "core.sqlite"));
    try {
      const changed = db
        .prepare(
          "UPDATE meta SET value = 'unreadable' WHERE key LIKE 'folder_taken:%'",
        )
        .run();
      expect(changed.changes, "there was no removal record to spoil").toBe(1);
    } finally {
      db.close();
    }
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await removingIn(made)).toEqual([
      {
        path: "Note 1.md",
        item_id: note(1).id,
        reason: expect.stringMatching(
          /cannot read its record.*`marfa folders scan <DIR>`/,
        ),
      },
    ]);
    rmSync(join(made.dir, "Note 1.md"));
    // The witness: the same folder sends a delete for a file a person deleted.
    rmSync(join(made.dir, "Note 2.md"));
    const graceStarted = Date.now();
    await vi.waitFor(
      async () => {
        expect((await made.folder.scan()).ok).toBe(true);
        expect(
          (Date.now() - graceStarted) / 1000,
          "the rename grace has not run out, so a missing file would not be a delete yet",
        ).toBeGreaterThan(6);
        expect(await itemWrites(made)).toEqual([
          { kind: "delete_item", item_id: note(2).id },
        ]);
      },
      { timeout: 25_000, interval: 1_000 },
    );
    expect(await removingIn(made)).toEqual([]);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
  });

  it("holds the binding of a file another file replaced while its removal took it, and never sends that file or deletes its item", async () => {
    const { harness: made, door } = await unmatchedFolder(
      "unmatched-replaced-live",
      2,
    );
    const removed = await removedWhile(made, [
      () => renamedOver(made, "Note 1.md", "replacement text\n"),
      () => appendFileSync(join(made.dir, "Note 2.md"), "edited in place\n"),
    ]);
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.removed).toEqual([]);
    expect(removed.value.kept).toEqual([
      expect.objectContaining({
        path: "Note 1.md",
        kept: expect.stringMatching(/another file is at its path/),
      }),
      expect.objectContaining({
        path: "Note 2.md",
        kept: "it changed while it was being removed",
      }),
    ]);
    expect(await removingIn(made)).toEqual([
      {
        path: "Note 1.md",
        item_id: note(1).id,
        reason: expect.stringMatching(/another file is at its path/),
      },
    ]);
    expect((await made.folder.scan()).ok).toBe(true);
    // The witness: the file edited in place during the same removal is sent.
    expect(await itemWrites(made)).toEqual([
      { kind: "update_item", item_id: note(2).id },
    ]);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(JSON.stringify(sentUpdates(made))).not.toContain("replacement text");
    expect(read(made, "Note 1.md")).toBe("replacement text\n");
    rmSync(join(made.dir, "Note 1.md"));
    // The witness: the same folder sends a delete for a bound file a person deleted.
    rmSync(join(made.dir, "Note 2.md"));
    const graceStarted = Date.now();
    await vi.waitFor(
      async () => {
        expect((await made.folder.scan()).ok).toBe(true);
        expect(
          (Date.now() - graceStarted) / 1000,
          "the rename grace has not run out, so a missing file would not be a delete yet",
        ).toBeGreaterThan(6);
        expect(await itemWrites(made)).toEqual([
          { kind: "delete_item", item_id: note(2).id },
        ]);
      },
      { timeout: 25_000, interval: 1_000 },
    );
    expect(door.get(note(1).id)?.version, "the item was changed").toBe(2);
  });

  it("writes nothing at the path of a removal it holds, though it keeps the same unmatched file current before", async () => {
    const { harness: made, change } = await unmatchedLive(
      "unmatched-held-unwritten",
    );
    change(note(1).id, "first change elsewhere\n");
    expect((await made.folder.device().catchUp()).ok).toBe(true);
    expect((await made.folder.pull()).ok).toBe(true);
    expect(
      read(made, "Note 1.md"),
      "the witness: an unmatched file is kept current",
    ).toContain("first change elsewhere");

    const removed = await removedWhile(made, [
      () => renamedOver(made, "Note 1.md", "replacement text\n"),
    ]);
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    change(note(1).id, "second change elsewhere\n");
    expect((await made.folder.device().catchUp()).ok).toBe(true);
    const pulled = await made.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);

    expect(read(made, "Note 1.md")).toBe("replacement text\n");
    expect(await removingIn(made)).toEqual([
      {
        path: "Note 1.md",
        item_id: note(1).id,
        reason: expect.stringMatching(/another file is at its path/),
      },
    ]);
  });

  it("ends a removal record it cannot read with its binding, so another item written at the path is deleted as any other", async () => {
    const {
      harness: made,
      edges,
      door,
    } = await unmatchedLive("unmatched-unread-own-binding");
    await stoppedBeforeTakeAway(made);
    const db = new DatabaseSync(join(made.dir, ".marfa", "core.sqlite"));
    try {
      const changed = db
        .prepare(
          "UPDATE meta SET value = 'unreadable' WHERE key LIKE 'folder_taken:%'",
        )
        .run();
      expect(changed.changes, "there was no removal record to spoil").toBe(1);
    } finally {
      db.close();
    }
    mkdirSync(join(made.dir, "Moved"));
    renameSync(
      join(made.dir, "Note 1.md"),
      join(made.dir, "Moved", "Note 1.md"),
    );
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await boundUnmatched(made)).toContainEqual([
      "Moved/Note 1.md",
      note(1).id,
    ]);
    const another = {
      id: "01a00000-0000-7000-8000-0000000009a1",
      properties: { title: "Note 1", body: "another item\n" },
    };
    door.set(another.id, {
      properties: another.properties,
      type: "core.note",
      source_id: null,
      version: 1,
    });
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "item.created",
        wireItem({ ...another, type: "core.note", version: 1 }),
      ),
    );
    expect((await made.folder.device().catchUp()).ok).toBe(true);
    const pulled = await made.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(read(made, "Note 1.md")).toContain("another item");
    expect((await made.folder.scan()).ok).toBe(true);
    expect(await removingIn(made)).toEqual([]);

    rmSync(join(made.dir, "Note 1.md"));
    const graceStarted = Date.now();
    await vi.waitFor(
      async () => {
        expect((await made.folder.scan()).ok).toBe(true);
        expect(
          (Date.now() - graceStarted) / 1000,
          "the rename grace has not run out, so a missing file would not be a delete yet",
        ).toBeGreaterThan(6);
        expect(await itemWrites(made)).toContainEqual({
          kind: "delete_item",
          item_id: another.id,
        });
      },
      { timeout: 25_000, interval: 1_000 },
    );
  });

  it("removes through a binding the unmatched files it may, and keeps the rest and says why", async () => {
    const { harness: made, edges } = await unmatchedFolder("unmatched-binding");
    appendFileSync(join(made.dir, "Note 2.md"), "changed by hand\n");
    const changed = read(made, "Note 2.md");
    const bound = await openBindingFolder(made);
    try {
      const removed = await bound.bound.removeUnmatched([
        "Note 1.md",
        "Note 2.md",
      ]);
      expect(removed.ok, JSON.stringify(removed)).toBe(true);
      if (!removed.ok) return;
      expect(removed.value.removed).toEqual([
        { path: "Note 1.md", itemId: note(1).id },
      ]);
      expect(removed.value.ended).toBe(1);
      expect(removed.value.kept).toEqual([
        {
          path: "Note 2.md",
          itemId: note(2).id,
          reason: expect.stringMatching(/differ from what the folder wrote/),
        },
      ]);
    } finally {
      await bound.device.close();
    }
    expect(files(made)).toEqual(["Note 2.md", "Note 3.md"]);
    expect(read(made, "Note 2.md")).toBe(changed);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(placedPaths(edges)).toEqual(["Note 2.md", "Note 3.md"]);
  });

  it("takes away a new file whose item the query's states do not hold, as it takes any, and ends its record", async () => {
    const made = await folderHarness("unmatched-new-outside-state", {
      settings: { query: { types: ["core.note"], state: ["active"] } },
    });
    started.push(made);
    const edges = new EdgeDoor();
    scriptFolderWrites(made, { edges });
    writeFileSync(
      join(made.dir, "shelved.md"),
      "---\ntitle: Shelved\nstate: archived\n---\nwritten as archived\n",
    );
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(pushed.ok && pushed.value.pull?.unmatched).toBe(1);
    const listed = await made.folder.unmatched();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    expect(listed.value.unmatched.map((file) => file.path)).toEqual([
      "shelved.md",
    ]);
    expect(
      listed.value.unmatched[0]?.kept,
      "a new file outside the query's states was reported as one removal would keep",
    ).toBeUndefined();
    const removed = await made.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.removed.map((file) => file.path)).toEqual([
      "shelved.md",
    ]);
    expect(removed.value.kept).toEqual([]);
    expect(existsSync(join(made.dir, "shelved.md"))).toBe(false);
    const later = await made.folder.pull();
    expect(later.ok && later.value.unmatched, JSON.stringify(later)).toBe(0);
  });

  it("takes files away from a folder a watch holds, and is refused while the first sync waits", async () => {
    const { harness: made } = await unmatchedFolder("unmatched-held");
    const watched = made.folder.watch();
    try {
      await vi.waitFor(() => expect(watched.stderr).toContain("watching"), {
        timeout: 30_000,
        interval: 100,
      });
      const removed = await made.folder.removeUnmatched({ yes: true });
      expect(removed.ok, JSON.stringify(removed)).toBe(true);
      expect(files(made)).toEqual([]);
      expect(watched.running(), watched.stderr).toBe(true);
      expect(watched.stdout).toContain('"code":"handed_over"');
    } finally {
      await watched.stop();
    }

    const first = await folderHarness("unmatched-first-sync", {
      confirm: false,
      hydrate: false,
      files: { "mine.md": "---\ntitle: Mine\n---\nbody\n" },
    });
    started.push(first);
    const waiting = await first.folder.removeUnmatched({ yes: true });
    expect(waiting.ok).toBe(false);
    if (!waiting.ok) expect(waiting.refusal.code).toBe("first_sync_waiting");
  });
});
