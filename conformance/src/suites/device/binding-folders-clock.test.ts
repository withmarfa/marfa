import {
  existsSync,
  readFileSync,
  readdirSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FolderSettings } from "../../device/cli-adapter.js";
import { StreamFeed } from "../../device/scripted-server.js";
import {
  bindingFolderHarness,
  folderTold,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import { pollUntil } from "../../utils/wait.js";
import { untilHeld } from "./binding.shared.js";
import { folderHarness, KEY, scriptFolderItem } from "./harness.js";
import {
  EdgeDoor,
  scriptFolderChanges,
  scriptFolderWrites,
  settingsFile,
} from "./folders.shared.js";

/** The wait that looks for a command asking for the folder is always on the clock. */
const LOOK_WAIT_MS = 200;

/** The folder watch's settle wait and the longest it holds a pass back, as the core sets them. */
const SETTLE_MS = 250;
const CEILING_MS = 5_000;
/** A step the settle wait outlasts, and the most of them that leave the ceiling ahead. */
const STEP_MS = SETTLE_MS - 1;
const STEPS = Math.floor((CEILING_MS - 1) / STEP_MS);

const made: { stop(): Promise<void> }[] = [];
afterEach(async () => {
  for (const harness of made.splice(0).reverse()) await harness.stop();
});

async function prepared(
  label: string,
  files: Record<string, string> = {},
  more: FolderSettings = {},
  peerSettings?: FolderSettings,
) {
  const edges = new EdgeDoor();
  const feed = new StreamFeed();
  let watching = false;
  const held = edges.held(feed);
  const harness = await bindingFolderHarness(label, {
    files,
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
      ...more,
    },
    // Only the watch's stream is held; the other folder's runs to its end.
    events: [
      (request) =>
        (watching && request.headers.authorization !== `Bearer ${PEER_KEY}`
          ? held
          : edges.stream())(request),
    ],
  });
  made.push(harness);
  // Before the item doors, whose read would answer for any id.
  const peerRow =
    peerSettings && scriptFolderItem(harness.server, peerSettings);
  const rows = scriptFolderWrites(harness, { edges });
  const synced = await harness.bound.sync();
  expect(synced.ok, JSON.stringify(synced)).toBe(true);
  const peer =
    peerRow &&
    (await folderHarness(`${label}-peer`, {
      sharing: { server: harness.server, key: PEER_KEY },
      folder: peerRow,
      registry: harness.registry,
    }));
  if (peer) made.push(peer);
  watching = true;
  return { ...harness, served: rows, peer };
}

const PEER_KEY = `${KEY}-peer`;

function busy(change: number): string {
  return `change ${String(change).padStart(2, "0")}\n`;
}

/** The clock stays fixed from the first pass's start through its completion. */
async function startFirstPass(harness: BindingFolderHarness) {
  const { bound, device } = harness;
  await device.hooks.hold("folder-pass-start");
  await device.hooks.hold("folder-pass-ended");
  await device.hooks.hold("folder-file-changed");
  const watch = await bound.watch();
  await folderTold(watch, "watching");
  // A settled settings-file notification starts this pass independently of
  // the ceiling under test and introduces no additional scanned file.
  // Watching is told before that notification is delivered, and the manual
  // clock stays put until the watch takes one, so the same bytes are written
  // again until it does.
  const settings = settingsFile(harness);
  await vi.waitFor(
    async () => {
      if ((await device.hooks.waiting("folder-file-changed")) < 1) {
        writeFileSync(settings, readFileSync(settings));
      }
      expect(
        await device.hooks.waiting("folder-file-changed"),
        "no call was held at folder-file-changed",
      ).toBeGreaterThanOrEqual(1);
    },
    { timeout: 20_000, interval: 50 },
  );
  await device.clock.advance(250);
  await device.hooks.release("folder-file-changed");
  await untilPassStart(device);
  await device.hooks.release("folder-pass-start");
  return watch;
}

/**
 * Waits until the first pass stands at its start. One write can reach the
 * watch as several notifications, and the watch dates each by the clock when
 * it arrives, so one that arrives after the clock moved restarts the settle
 * wait. Each time the watch is back on that wait, the clock steps to its end.
 */
async function untilPassStart(device: BindingFolderHarness["device"]) {
  await vi.waitFor(
    async () => {
      if ((await device.hooks.waiting("folder-pass-start")) > 0) return;
      const settling = (await device.clock.waits())
        .filter((wait) => wait.askedMs !== LOOK_WAIT_MS)
        .map((wait) => wait.leftMs)
        .filter(
          (left): left is number => left !== null && left > 0 && left <= 250,
        );
      if (settling.length > 0)
        await device.clock.advance(Math.min(...settling));
      expect(
        await device.hooks.waiting("folder-pass-start"),
        "the initial pass did not start after its wake settled",
      ).toBe(1);
    },
    { timeout: 10_000, interval: 5 },
  );
}

/** A pass that ends first never reaches its pull, and the wait says so at once. */
async function untilPull(
  device: BindingFolderHarness["device"],
  watch: Awaited<ReturnType<typeof startFirstPass>>,
) {
  const stood = await vi.waitFor(
    async () => {
      if ((await device.hooks.waiting("folder-pass-pull")) > 0) return "pull";
      if ((await device.hooks.waiting("folder-pass-ended")) > 0) return "ended";
      throw new Error(
        `no call was held at folder-pass-pull; the watch told ${JSON.stringify(watch.kinds)}`,
      );
    },
    { timeout: 10_000, interval: 5 },
  );
  expect(stood, "the pass ended without reaching its pull").toBe("pull");
}

async function nextTurn(harness: BindingFolderHarness) {
  const { device } = harness;
  await device.hooks.hold("folder-watch-turn");
  await device.hooks.release("folder-pass-ended");
  await untilHeld(device, "folder-watch-turn");
  await device.hooks.hold("folder-pass-ended");
}

async function nextPass(harness: BindingFolderHarness) {
  const { device } = harness;
  await nextTurn(harness);
  await device.clock.advance(5_000);
  const settings = settingsFile(harness);
  writeFileSync(settings, readFileSync(settings));
  await device.hooks.release("folder-watch-turn");
  await untilHeld(device, "folder-pass-ended");
}

/**
 * Moves the clock, then waits until the watch has taken the step: its own wait
 * is back on the clock, or it stands at `heldAt`, a point it stops at once a
 * pass has ended.
 *
 * The watch dates what it meets by the clock at the turn that meets it, so a
 * clock moved again before the watch took the last step gives it a later date
 * than the steps it was meant to see. The 200 ms wait that looks for a command
 * asking for the folder is always on the clock and says nothing of the watch.
 */
async function advanceWithWatch(
  device: BindingFolderHarness["device"],
  ms: number,
  heldAt?: string,
) {
  await device.clock.advance(ms);
  await vi.waitFor(
    async () => {
      if (heldAt !== undefined && (await device.hooks.waiting(heldAt)) > 0) {
        return;
      }
      const waits = await device.clock.waits();
      expect(
        waits.filter((wait) => wait.askedMs !== LOOK_WAIT_MS).length,
        "the watch did not take the step",
      ).toBeGreaterThan(0);
    },
    { timeout: 10_000, interval: 5 },
  );
}

function notesIn(dir: string): string[] {
  return readdirSync(dir)
    .filter((name) => name !== ".marfa")
    .sort();
}

describe("folder clock and scan boundaries", () => {
  it("defers a missing file until the five-second rename grace ends", async () => {
    const harness = await prepared("binding-delete-grace", {
      "note.md": "original\n",
    });
    const { bound, device } = harness;
    expect((await bound.testOpen()).ok).toBe(true);
    unlinkSync(join(harness.dir, "note.md"));
    const first = await bound.testScan();
    expect(first.ok && [first.value.missing, first.value.deleted]).toEqual([
      1, 0,
    ]);
    await device.clock.advance(4_999);
    const before = await bound.testScan();
    expect(before.ok && before.value.deleted).toBe(0);
    await device.clock.advance(1);
    const after = await bound.testScan();
    expect(after.ok && after.value.deleted).toBe(1);
    expect((await bound.testClose()).ok).toBe(true);
  });

  it("counts a file whose create the server has not answered waiting, and unchanged once it has", async () => {
    const harness = await prepared("binding-scan-waiting");
    const { bound, dir } = harness;
    expect((await bound.testOpen()).ok).toBe(true);
    writeFileSync(join(dir, "note.md"), "original\n");
    const created = await bound.testScan();
    expect(
      created.ok && [created.value.created, created.value.waiting],
    ).toEqual([1, 0]);
    const waiting = await bound.testScan();
    expect(
      waiting.ok && [waiting.value.unchanged, waiting.value.waiting],
    ).toEqual([0, 1]);
    // The witness: once the create is sent, the same file is unchanged.
    const sent = await bound.testDrain();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    const settled = await bound.testScan();
    expect(
      settled.ok && [settled.value.unchanged, settled.value.waiting],
    ).toEqual([1, 0]);
    expect((await bound.testClose()).ok).toBe(true);
  });

  it.each([
    {
      named: "ten minutes where the folder names none",
      more: {},
      seconds: 600,
    },
    {
      named: "the folder's own interval",
      more: { full_pass_interval_seconds: 120 },
      seconds: 120,
    },
  ])(
    "performs a full first pass and the first pass past $named",
    async ({ more, seconds }) => {
      const harness = await prepared("binding-periodic-scan", {}, more);
      const { device } = harness;
      await startFirstPass(harness);
      await untilHeld(device, "folder-pass-ended");
      expect(await device.hooks.reached("folder-full-scan")).toBe(1);
      await nextTurn(harness);
      await device.clock.advance(seconds * 1000 - 1);
      writeFileSync(join(harness.dir, "wake.md"), "before the boundary\n");
      await device.hooks.release("folder-watch-turn");
      // inotify can report an earlier access before the write notification;
      // either wake may legitimately finish this due pass.
      await untilHeld(device, "folder-pass-ended");
      expect(await device.hooks.reached("folder-full-scan")).toBe(1);
      expect(await device.hooks.reached("folder-quick-scan")).toBe(1);

      await nextTurn(harness);
      // Every wake is due after this interval, even if a filesystem reports
      // the preceding pass's changes before this write.
      await device.clock.advance(5_000);
      writeFileSync(join(harness.dir, "wake.md"), "after the boundary\n");
      await device.hooks.release("folder-watch-turn");
      await untilHeld(device, "folder-pass-ended");
      expect(await device.hooks.reached("folder-full-scan")).toBe(2);
      expect(await device.hooks.reached("folder-quick-scan")).toBe(1);
      await device.hooks.release("folder-pass-ended");
    },
  );

  it("holds a delete it could not tell from a move through every later pass of a watch, until the person trashes it through the binding", async () => {
    const harness = await prepared("binding-kept-look", {
      "note.md": "original\n",
    });
    const { bound, device } = harness;
    const deletes = () =>
      harness.server.requests.filter(
        (request) =>
          request.method === "DELETE" && request.pathname.startsWith("/items/"),
      ).length;
    const listed = readFileSync(harness.registry);
    const watch = await bound.watch();
    await folderTold(watch, "watching");
    const run = async (ms: number, step = 1_000) => {
      for (let left = ms; left > 0; left -= step) {
        await advanceWithWatch(device, Math.min(step, left));
      }
    };
    await run(2_000);
    writeFileSync(harness.registry, "not a registry");
    // The filesystem may report the removal long after it, so the clock stays
    // put until the watch has taken the change: dated by the clock it meets,
    // a removal reported after the steps would start its grace past them.
    await device.hooks.hold("folder-file-changed");
    unlinkSync(join(harness.dir, "note.md"));
    await untilHeld(device, "folder-file-changed");
    await device.hooks.release("folder-file-changed");
    await run(30_000);
    expect(
      deletes(),
      "the witness: a delete that may be a move to a folder that cannot be read was sent",
    ).toBe(0);

    const held = await bound.held();
    expect(held.ok && held.value.map((file) => file.path)).toEqual(["note.md"]);

    writeFileSync(harness.registry, listed);
    await run(11 * 60_000, 30_000);
    expect(
      deletes(),
      "a later pass of the watch turned a held delete into a delete",
    ).toBe(0);
    const still = await bound.held();
    expect(still.ok && still.value.map((file) => file.path)).toEqual([
      "note.md",
    ]);

    let trashed: Awaited<ReturnType<typeof bound.trashHeld>> | undefined;
    void bound.trashHeld(["note.md"]).then((answer) => {
      trashed = answer;
    });
    await vi.waitFor(
      async () => {
        await device.clock.advance(LOOK_WAIT_MS);
        expect(trashed, "the watch did not let the folder go").toBeDefined();
      },
      { timeout: 10_000, interval: 20 },
    );
    expect(trashed?.ok && trashed.value.trashed).toEqual(["note.md"]);
    await run(2_000);
    await vi.waitFor(
      () => {
        expect(deletes(), "the trashed held file's delete was not sent").toBe(
          1,
        );
      },
      { timeout: 5_000, interval: 10 },
    );
  });

  it("releases a file another folder has yet to take within a minute of that folder taking it, with no full pass", async () => {
    const harness = await prepared(
      "binding-arriving-look",
      { "note.txt": "original\n" },
      {},
      { query: { types: ["core.note"] } },
    );
    const { bound, device } = harness;
    const peer = harness.peer!;
    const deletes = () =>
      harness.server.requests.filter(
        (request) =>
          request.method === "DELETE" && request.pathname.startsWith("/items/"),
      ).length;
    const watch = await bound.watch();
    await folderTold(watch, "watching");
    const run = async (ms: number) => {
      for (let left = ms; left > 0; left -= 1_000) {
        await advanceWithWatch(device, Math.min(1_000, left));
      }
    };
    await run(2_000);
    await device.hooks.hold("folder-file-changed");
    renameSync(join(harness.dir, "note.txt"), join(peer.dir, "note.txt"));
    await untilHeld(device, "folder-file-changed");
    await device.hooks.release("folder-file-changed");
    await run(30_000);
    const missing = async () => {
      const status = await bound.status();
      expect(status.ok, JSON.stringify(status)).toBe(true);
      return status.ok
        ? status.value.files.some(
            (file) => file.path === "note.txt" && file.state === "waiting",
          )
        : false;
    };
    expect(
      await missing(),
      "the witness: the binding of a file another folder has yet to take was released",
    ).toBe(true);

    // The blocked stream leaves only the watch's scan able to release the binding.
    const taken = await peer.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    await run(65_000);
    await vi.waitFor(
      async () => {
        expect(
          await missing(),
          "the binding waited for the full pass, ten minutes off, instead of a quick pass a minute after the last look",
        ).toBe(false);
      },
      { timeout: 5_000, interval: 10 },
    );
    expect(deletes(), "a file the other folder took was trashed").toBe(0);
  });

  it("keeps each folder's own interval where two folders of one machine are watched at once", async () => {
    const own = await prepared(
      "binding-two-intervals-own",
      {},
      { full_pass_interval_seconds: 120 },
    );
    const named = await prepared("binding-two-intervals-default");
    const both = [own, named];
    for (const harness of both) {
      await startFirstPass(harness);
      await untilHeld(harness.device, "folder-pass-ended");
      expect(await harness.device.hooks.reached("folder-full-scan")).toBe(1);
      await nextTurn(harness);
    }
    for (const harness of both) {
      await harness.device.clock.advance(120_000);
      writeFileSync(join(harness.dir, "wake.md"), "two minutes on\n");
      await harness.device.hooks.release("folder-watch-turn");
      await untilHeld(harness.device, "folder-pass-ended");
    }
    expect(
      await own.device.hooks.reached("folder-full-scan"),
      "the folder that names two minutes took no full pass",
    ).toBe(2);
    expect(
      await named.device.hooks.reached("folder-full-scan"),
      "the folder that names none took a full pass at the other's interval",
    ).toBe(1);
    expect(await named.device.hooks.reached("folder-quick-scan")).toBe(1);
    for (const harness of both) {
      await harness.device.hooks.release("folder-pass-ended");
    }
  });

  it("takes an interval edited in the settings file at the next pass of the running watch", async () => {
    const harness = await prepared(
      "binding-interval-changed",
      {},
      { full_pass_interval_seconds: 3_600 },
    );
    const { device, dir } = harness;
    const sent = scriptFolderChanges(harness);
    await startFirstPass(harness);
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-full-scan")).toBe(1);

    // The witness: two minutes on, an hour-long interval leaves the pass quick.
    await nextTurn(harness);
    await device.clock.advance(120_000);
    writeFileSync(join(dir, "wake.md"), "two minutes on\n");
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-full-scan")).toBe(1);
    expect(await device.hooks.reached("folder-quick-scan")).toBe(1);

    await nextTurn(harness);
    const settings = settingsFile(harness);
    writeFileSync(
      settings,
      readFileSync(settings, "utf8").replace(
        /full_pass_interval_seconds: 3600/,
        "full_pass_interval_seconds: 120",
      ),
    );
    await device.clock.advance(5_000);
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(sent, "the edited interval was not sent").toHaveLength(1);
    expect(sent[0]?.full_pass_interval_seconds).toBe(120);

    await nextTurn(harness);
    await device.clock.advance(5_000);
    writeFileSync(join(dir, "wake.md"), "past the new interval\n");
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(
      await device.hooks.reached("folder-full-scan"),
      "the watch went on at the interval it started with",
    ).toBe(2);
    await device.hooks.release("folder-pass-ended");
  });

  it("reads a save made during a scan on a subsequent pass", async () => {
    const harness = await prepared("binding-scan-race", {
      "note.md": "first body\n",
    });
    const { device, served } = harness;
    const path = join(harness.dir, "note.md");
    const before = readFileSync(path, "utf8");
    await device.hooks.hold("folder-scan-read");
    await startFirstPass(harness);
    await untilHeld(device, "folder-scan-read");
    writeFileSync(
      path,
      before.replace("first body", "later body with more bytes"),
    );
    await device.hooks.release("folder-scan-read");
    await untilHeld(device, "folder-pass-ended");
    await nextTurn(harness);
    await device.clock.advance(5_000);
    // A separate file supplies a wake without changing the raced file's stat.
    writeFileSync(join(harness.dir, "wake.md"), "wake the next pass\n");
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-full-scan")).toBe(1);
    expect(await device.hooks.reached("folder-quick-scan")).toBe(1);
    expect(
      [...served.values()].some((row) =>
        String(row.properties.body).includes("later body with more bytes"),
      ),
    ).toBe(true);
    await device.hooks.release("folder-pass-ended");
    expect(readFileSync(path, "utf8")).toContain("later body with more bytes");
  });

  it("writes back no file moved between a watch pass's scan and its pull, and follows the move on the next pass", async () => {
    const harness = await prepared("binding-pass-moved");
    const { device, dir, served } = harness;
    writeFileSync(join(dir, "new.md"), "---\ntitle: New\n---\nwords\n");
    await device.hooks.hold("folder-pass-pull");
    const watch = await startFirstPass(harness);
    await untilPull(device, watch);
    expect(served.size).toBe(1);
    renameSync(join(dir, "new.md"), join(dir, "moved.md"));
    await device.hooks.release("folder-pass-pull");
    await untilHeld(device, "folder-pass-ended");
    expect(
      existsSync(join(dir, "new.md")),
      "the pull wrote a moved file back at its old path, so the note is in the folder twice",
    ).toBe(false);

    await nextPass(harness);
    expect(notesIn(dir)).toEqual(["moved.md"]);
    const id = [...served.keys()][0];
    expect(readFileSync(join(dir, "moved.md"), "utf8")).toContain(
      `marfa_id: ${id}`,
    );
    expect(served.size).toBe(1);
    await device.hooks.release("folder-pass-ended");
  });

  it("writes back no file deleted between a watch pass's scan and its pull, and sends its delete after the grace", async () => {
    const harness = await prepared("binding-pass-deleted");
    const { device, dir, served, server } = harness;
    writeFileSync(join(dir, "new.md"), "---\ntitle: New\n---\nwords\n");
    await device.hooks.hold("folder-pass-pull");
    const watch = await startFirstPass(harness);
    await untilPull(device, watch);
    const id = [...served.keys()][0];
    unlinkSync(join(dir, "new.md"));
    await device.hooks.release("folder-pass-pull");
    await untilHeld(device, "folder-pass-ended");
    expect(
      existsSync(join(dir, "new.md")),
      "the pull wrote back a file the person deleted",
    ).toBe(false);

    // The next pass journals the delete, and the one past the grace sends it.
    await nextPass(harness);
    expect(existsSync(join(dir, "new.md"))).toBe(false);
    const deletes = () =>
      server.requests.filter(
        (request) =>
          request.method === "DELETE" && request.pathname === `/items/${id}`,
      ).length;
    expect(deletes()).toBe(0);
    await nextPass(harness);
    expect(deletes()).toBe(1);
    expect(notesIn(dir)).toEqual([]);
    await device.hooks.release("folder-pass-ended");
  });

  it("sends the delete of a file whose grace ends after the sweep passed it over, with no event to wake the watch", async () => {
    const harness = await prepared("binding-grace-ends-in-pass", {
      "note.md": "---\ntitle: Note\n---\nwords\n",
    });
    const { device, dir, server } = harness;
    const deletes = () =>
      server.requests.filter(
        (request) =>
          request.method === "DELETE" && request.pathname.startsWith("/items/"),
      ).length;
    unlinkSync(join(dir, "note.md"));
    await device.hooks.hold("folder-pass-pull");
    const watch = await startFirstPass(harness);
    // The sweep is done, inside the grace, and the pass is not.
    await untilPull(device, watch);
    expect(deletes()).toBe(0);
    await device.clock.advance(5_000);
    await device.hooks.release("folder-pass-pull");
    await untilHeld(device, "folder-pass-ended");
    expect(deletes()).toBe(0);

    await nextTurn(harness);
    await device.hooks.release("folder-watch-turn");
    for (
      let seconds = 0;
      seconds < 60 && (await device.hooks.waiting("folder-pass-ended")) === 0;
      seconds += 1
    ) {
      await advanceWithWatch(device, 1_000, "folder-pass-ended");
    }
    expect(
      await device.hooks.waiting("folder-pass-ended"),
      "the watch came to rest with a file past its grace and undecided",
    ).toBe(1);
    expect(deletes()).toBe(1);
    await device.hooks.release("folder-pass-ended");
  });

  it("renders no file on a quick or full pass of a quiet folder, and renders one after an edit", async () => {
    const harness = await prepared("binding-quiet-pass", {
      "first.md": "---\ntitle: First\n---\nfirst words\n",
      "second.md": "---\ntitle: Second\n---\nsecond words\n",
    });
    const { device, dir } = harness;
    const contents = () =>
      Object.fromEntries(
        notesIn(dir).map((name) => [name, readFileSync(join(dir, name))]),
      );
    await startFirstPass(harness);
    await untilHeld(device, "folder-pass-ended");
    // A pull's own writes come back to the next pass, which can render once
    // more before the folder is quiet.
    let rendered = await device.hooks.reached("folder-render");
    for (let pass = 0; pass < 3; pass += 1) {
      await nextPass(harness);
      const now = await device.hooks.reached("folder-render");
      if (now === rendered) break;
      rendered = now;
    }
    const before = contents();

    await nextPass(harness);
    expect(await device.hooks.reached("folder-quick-scan")).toBeGreaterThan(0);
    expect(
      await device.hooks.reached("folder-render"),
      "a quick pass of a quiet folder rendered a file",
    ).toBe(rendered);

    await nextTurn(harness);
    await device.clock.advance(600_000);
    const settings = settingsFile(harness);
    writeFileSync(settings, readFileSync(settings));
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-full-scan")).toBe(2);
    expect(
      await device.hooks.reached("folder-render"),
      "a full pass of a quiet folder rendered a file",
    ).toBe(rendered);
    expect(contents()).toEqual(before);

    // The witness: the same pass after an edit renders.
    await nextTurn(harness);
    await device.clock.advance(5_000);
    const edited = readFileSync(join(dir, "first.md"), "utf8").replace(
      "first words",
      "edited words",
    );
    writeFileSync(join(dir, "first.md"), edited);
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-render")).toBeGreaterThan(
      rendered,
    );
    await device.hooks.release("folder-pass-ended");
  });

  it("renders only the file an edit changes, and every file once an hour", async () => {
    const names = ["one", "two", "three", "four", "five", "six"];
    const harness = await prepared(
      "binding-selective-render",
      Object.fromEntries(
        names.map((name) => [
          `${name}.md`,
          `---\ntitle: ${name}\n---\nwords\n`,
        ]),
      ),
    );
    const { device, dir } = harness;
    await startFirstPass(harness);
    await untilHeld(device, "folder-pass-ended");
    // The witness: the first pull of a watch renders every file.
    let rendered = await device.hooks.reached("folder-render");
    expect(rendered).toBeGreaterThanOrEqual(names.length);
    const quiet = async () => {
      for (let pass = 0; pass < 4; pass += 1) {
        await nextPass(harness);
        const now = await device.hooks.reached("folder-render");
        expect(
          now - rendered,
          "a pass rendered a file no change reached",
        ).toBeLessThanOrEqual(1);
        if (now === rendered) return;
        rendered = now;
      }
      throw new Error("four passes after one edit each rendered a file");
    };
    await quiet();

    const patches = () =>
      harness.server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.pathname.startsWith("/items/"),
      ).length;
    const sent = patches();
    writeFileSync(
      join(dir, "one.md"),
      readFileSync(join(dir, "one.md"), "utf8").replace("words", "edited"),
    );
    // The edit's notifications can reach the watch after those of the settings
    // writes before it, so passes run until one has sent the edit. Each pass
    // moves the clock 5 s: the cap leaves the notification real time to arrive
    // and keeps the passes well short of the 600 s that a full pass is due,
    // which would find the edit without any notification.
    const fullScans = await device.hooks.reached("folder-full-scan");
    for (let pass = 0; pass < 100 && patches() === sent; pass += 1) {
      await nextPass(harness);
      expect(
        await device.hooks.reached("folder-full-scan"),
        "a full pass ran before the edit was sent",
      ).toBe(fullScans);
    }
    expect(patches(), "no quick pass sent the edit").toBe(sent + 1);
    const edited = await device.hooks.reached("folder-render");
    expect(edited - rendered, "the edit was not rendered once").toBe(1);
    rendered = edited;
    await quiet();
    const contents = Object.fromEntries(
      notesIn(dir).map((name) => [name, readFileSync(join(dir, name), "utf8")]),
    );

    await nextTurn(harness);
    await device.clock.advance(3_600_000);
    const settings = settingsFile(harness);
    writeFileSync(settings, readFileSync(settings));
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(
      (await device.hooks.reached("folder-render")) - rendered,
      "the hourly pass rendered every file",
    ).toBe(names.length);
    expect(await device.hooks.reached("folder-render-missed")).toBe(0);
    expect(
      Object.fromEntries(
        notesIn(dir).map((name) => [
          name,
          readFileSync(join(dir, name), "utf8"),
        ]),
      ),
    ).toEqual(contents);
    await device.hooks.release("folder-pass-ended");
  });

  it("rewrites at the hourly render a file the choice of files to render left out", async () => {
    const harness = await prepared("binding-selective-missed", {
      "one.md": "---\ntitle: one\n---\nwords\n",
      "two.md": "---\ntitle: two\n---\nwords\n",
    });
    const { device, dir } = harness;
    await startFirstPass(harness);
    await untilHeld(device, "folder-pass-ended");
    for (let pass = 0; pass < 3; pass += 1) {
      const before = await device.hooks.reached("folder-render");
      await nextPass(harness);
      if ((await device.hooks.reached("folder-render")) === before) break;
    }

    await device.hooks.fail("folder-selection-narrow");
    await nextTurn(harness);
    await device.clock.advance(5_000);
    writeFileSync(
      join(dir, "one.md"),
      readFileSync(join(dir, "one.md"), "utf8").replace("words", "edited"),
    );
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    // A pass reads the edit only once the file system reports it, which moving the clock does not hurry.
    await vi.waitFor(
      async () => {
        await nextPass(harness);
        expect(
          harness.server.requests.some(({ method }) => method === "PATCH"),
          "no pass sent the edit",
        ).toBe(true);
      },
      { timeout: 20_000, interval: 50 },
    );
    await device.hooks.fail("folder-selection-narrow", false);
    const left = readFileSync(join(dir, "one.md"), "utf8");
    expect(await device.hooks.reached("folder-render-missed")).toBe(0);

    await nextTurn(harness);
    await device.clock.advance(3_600_000);
    const settings = settingsFile(harness);
    writeFileSync(settings, readFileSync(settings));
    await device.hooks.release("folder-watch-turn");
    await untilHeld(device, "folder-pass-ended");
    expect(await device.hooks.reached("folder-render-missed")).toBe(1);
    expect(readFileSync(join(dir, "one.md"), "utf8")).not.toBe(left);
    await device.hooks.release("folder-pass-ended");
  });

  it("starts a pass after five seconds even while filesystem changes keep arriving", async ({
    signal,
  }) => {
    // Made before the watch, and rewritten in place at one length, so each
    // write reaches the watch as one change: inotify reports a new file's
    // creation and its first write apart, and the wait for each write would
    // then be met by the one before it.
    const harness = await prepared("binding-settle-ceiling", {
      "busy.md": busy(0),
    });
    const { device } = harness;
    await startFirstPass(harness);
    await untilHeld(device, "folder-pass-ended");
    const initial = await device.hooks.reached("folder-pass-start");
    await nextTurn(harness);
    await device.hooks.hold("folder-pass-start");
    await device.hooks.release("folder-watch-turn");
    // The watch dates a change by the clock when the file system reports it,
    // and a report can come after the clock has moved on. The clock moves
    // again only once the watch is waiting out a settle wait that began at the
    // present instant, so its last change is never a step old.
    for (let step = 1; step <= STEPS; step += 1) {
      const elapsed = step * STEP_MS;
      await device.clock.advance(STEP_MS);
      writeFileSync(join(harness.dir, "busy.md"), busy(step), { flag: "r+" });
      await pollUntil(
        `the watch to wait out a settle that began ${String(elapsed)} ms after its last pass`,
        async () => {
          expect(
            await device.hooks.waiting("folder-pass-start"),
            `a pass started ${String(elapsed)} ms after the last, before the five-second ceiling`,
          ).toBe(0);
          const asked = Math.min(SETTLE_MS, CEILING_MS - elapsed);
          const waits = await device.clock.waits();
          return waits.some(
            (wait) => wait.askedMs === asked && wait.leftMs === asked,
          )
            ? true
            : undefined;
        },
        signal,
        20,
      );
    }
    expect(await device.hooks.reached("folder-pass-start")).toBe(initial);
    // The ceiling is reached while the last change is younger than the settle
    // wait, so only the ceiling can start the pass.
    await device.clock.advance(STEP_MS);
    writeFileSync(join(harness.dir, "busy.md"), busy(STEPS + 1), {
      flag: "r+",
    });
    await pollUntil(
      "the five-second ceiling to start the next pass while changes remained unsettled",
      async () =>
        (await device.hooks.waiting("folder-pass-start")) > 0
          ? true
          : undefined,
      signal,
      20,
    );
    expect(await device.hooks.reached("folder-pass-start")).toBe(initial + 1);
  });
});
