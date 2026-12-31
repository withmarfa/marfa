import { describe, expect, it, vi } from "vitest";
import { randomUUID } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import { CliFolder } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { png } from "../../utils/avatars.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { withFault } from "../../utils/device-faults.js";
import { DAY_MS } from "../../utils/moved-clock.js";
import { runJob } from "../../utils/own-blob-server.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import { pollUntil } from "../../utils/wait.js";
import { advanceClock } from "../../../scripts/marfa-server.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, ageLogPast, value, world } from "./server-restored.shared.js";
import type { World } from "./server-restored.shared.js";

const note = (title: string, body: string): string =>
  `---\ntitle: ${title}\n---\n${body}\n`;

interface Mac {
  base: string;
  registry: string;
  at(name: string): CliFolder;
}

/** A Mac of its own: a directory for its folders and a registry and watch record beside them. */
function mac(w: World, label: string, key = w.original.workingKey): Mac {
  const base = tempFolder(`marfa-${label}-`);
  const registry = join(base, "folders.json");
  return {
    base,
    registry,
    at(name) {
      const dir = join(base, name);
      if (!existsSync(dir)) mkdirSync(dir);
      return new CliFolder(dir, {
        binary: requireBinary(),
        url: w.url,
        key,
        registry,
      });
    },
  };
}

interface Followed {
  folder: string;
  a: CliFolder;
  mac: Mac;
}

/** A folder of notes followed by directory A, which holds `Note.md`, pushed. */
async function followed(w: World, label: string): Promise<Followed> {
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const on = mac(w, label);
  const a = on.at("A");
  value(await a.add(made.data.item.id));
  writeFileSync(join(a.dir, "Note.md"), note("Note", "before the image"));
  value(await a.push());
  return { folder: made.data.item.id, a, mac: on };
}

function edit(folder: CliFolder, from: string, to: string): void {
  const path = join(folder.dir, "Note.md");
  const text = readFileSync(path, "utf8");
  expect(text).toContain(from);
  writeFileSync(path, text.replace(from, to));
}

function idOf(folder: CliFolder, name = "Note.md"): string {
  return (
    /^marfa_id: (.+)$/m.exec(
      readFileSync(join(folder.dir, name), "utf8"),
    )?.[1] ?? ""
  );
}

/** Each Markdown file in the directory with its text, `.marfa` left out. */
function files(dir: string): Record<string, string> {
  return Object.fromEntries(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((name) => name.endsWith(".md") && !name.startsWith(".marfa"))
      .map((name) => [name, readFileSync(join(dir, name), "utf8")]),
  );
}

function stopped(answer: Outcome<unknown>): string {
  expect(answer.ok, JSON.stringify(answer)).toBe(false);
  const raw = answer.ok ? "" : answer.refusal.raw;
  expect(raw).toContain("server_restored");
  return raw;
}

/** What the folder sent to the server from `since` on: every request but a read, a read by `POST /items/bulk-get` or `POST /items/titles` among them, and but the folder's report of its own health (`folder-sync/report-copy`), which carries no content. */
function sentSince(w: World, since: number): string[] {
  return w.writes
    .slice(since)
    .map((write) => write.line)
    .filter(
      (line) =>
        !/^PUT \/folders\/[^/]+\/status$/.test(line) &&
        line !== "POST /items/bulk-get" &&
        line !== "POST /items/titles",
    );
}

/** Another client's edits of the note, enough to take the restored log past every event the folder took after the image. */
async function editedElsewhere(
  w: World,
  id: string,
  times: number,
): Promise<void> {
  let version = (await w.client().getItem(id)).data?.item.version ?? 0;
  for (let at = 0; at < times; at += 1) {
    const edited = await w.client().updateItem(id, {
      properties: { body: `theirs ${String(at)}\n` },
      version,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    version += 1;
  }
}

interface WatchRecord {
  processes: Array<{
    folders: Array<{ dir: string; watching: boolean; reason: string | null }>;
  }>;
}

function watchEntry(on: Mac, dir: string) {
  const path = join(on.base, "folder-watch.json");
  if (!existsSync(path)) return undefined;
  return (JSON.parse(readFileSync(path, "utf8")) as WatchRecord).processes
    .flatMap((process) => process.folders)
    .find((folder) => folder.dir === dir);
}

// `reach/moves-type-topology`: every key's reach moves.
async function reachMoved(w: World): Promise<void> {
  const registered = await w.client().registerType({
    id: `user.reach-${randomUUID().slice(0, 8)}`,
    fields: { title: { type: "string" } },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}

/** Takes an image, moves the reach where `reach`, has the folder send an edit, and returns the image. */
async function sentPastImage(
  w: World,
  a: CliFolder,
  reach: boolean,
): Promise<string> {
  const image = await w.original.image();
  if (reach) await reachMoved(w);
  edit(a, "before the image", "after the image");
  if (reach) {
    // The first push finds the reach moved and sends nothing; the next builds the copy again and sends.
    const found = value(await a.push());
    expect(JSON.stringify(found.catch_up)).toContain("reach_changed");
  }
  const since = w.writes.length;
  const pushed = value(await a.push());
  expect(pushed.drain.answered).toBe(1);
  // The witness: the recorded writes hold what the folder sends.
  expect(sentSince(w, since)).not.toEqual([]);
  expect(
    (await w.client().getItem(idOf(a))).data?.item.properties,
  ).toMatchObject({ body: "after the image\n" });
  return image;
}

describe("a folder whose own server is rolled back to an earlier point", () => {
  it(
    "stops when the server's event log ends behind the cursor this folder holds, and sends, writes and deletes nothing",
    async () => {
      const w = await world("rolled-back-log-behind");
      const { a } = await followed(w, "rolled-back-log-behind");
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on = files(a.dir);
      const since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since), "the push sent after the rollback").toEqual(
        [],
      );
      expect(files(a.dir), "the push wrote into the directory").toEqual(on);
    },
    TIMEOUT,
  );

  it(
    "stops when the server's log holds another event where this folder's last one was, and writes the restored text over no file",
    async () => {
      const w = await world("rolled-back-anchor");
      const { a } = await followed(w, "rolled-back-anchor");
      const id = idOf(a);
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      // The restored server takes the note past the version this folder recorded, with text this folder never held.
      await editedElsewhere(w, id, 3);
      const on = files(a.dir);
      const since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since)).toEqual([]);
      expect(
        files(a.dir),
        "the restored text was written over the file",
      ).toEqual(on);
      expect(on["Note.md"]).toContain("after the image");
    },
    TIMEOUT,
  );

  it(
    "stops a pull that finds the server restored, and writes nothing",
    async () => {
      const w = await world("rolled-back-pull");
      const { a } = await followed(w, "rolled-back-pull");
      const id = idOf(a);
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      await editedElsewhere(w, id, 3);
      const on = files(a.dir);
      const since = w.writes.length;
      stopped(await a.pullCatchingUp());
      expect(sentSince(w, since), "the pull sent after the rollback").toEqual(
        [],
      );
      expect(
        files(a.dir),
        "the pull wrote the restored text over a file",
      ).toEqual(on);
      expect(on["Note.md"]).toContain("after the image");
    },
    TIMEOUT,
  );

  it(
    "stops when the server no longer holds a write it took from this folder, though its log reaches past the folder's cursor",
    async () => {
      const w = await world("rolled-back-write-lost");
      const { a } = await followed(w, "rolled-back-write-lost");
      const other = await w.client().createItem({
        type: "core.note",
        properties: { title: "Other", body: "elsewhere\n" },
      });
      expect(other.ok, JSON.stringify(other.error)).toBe(true);
      value(await a.push());
      const image = await w.original.image();
      // Sent and answered, and never shown back to this folder by a catch-up.
      edit(a, "before the image", "sent after the image");
      value(await a.pushSendOnly());
      await w.restore(image);
      // The restored log grows past the cursor, with events this folder's anchor does not name.
      await editedElsewhere(w, other.data!.item.id, 3);
      const since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since)).toEqual([]);
      expect(files(a.dir)["Note.md"]).toContain("sent after the image");
    },
    TIMEOUT,
  );

  it(
    "sends no edit a push --send-only finds waiting after the rollback",
    async () => {
      const w = await world("rolled-back-send-only");
      const { a } = await followed(w, "rolled-back-send-only");
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const since = w.writes.length;
      stopped(await a.pushSendOnly());
      expect(sentSince(w, since)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "sends no edit a watch started after the rollback finds waiting, ends the watch and records why",
    async (context) => {
      const w = await world("rolled-back-watch");
      const { a, mac: on } = await followed(w, "rolled-back-watch");
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on_disk = files(a.dir);
      const since = w.writes.length;
      const watch = a.watch();
      context.onTestFinished(() => watch.stop());
      await watch.exited();
      expect(watch.exitCode(), watch.stderr).not.toBe(0);
      expect(watch.stderr + watch.stdout).toContain("server_restored");
      expect(sentSince(w, since), "the watch sent after the rollback").toEqual(
        [],
      );
      expect(files(a.dir)).toEqual(on_disk);
      expect(watchEntry(on, a.dir)).toMatchObject({
        watching: false,
        reason: "server_restored",
      });
      // A second watch refuses at once, and sends nothing.
      const again = a.watch();
      context.onTestFinished(() => again.stop());
      await again.exited();
      expect(again.stderr + again.stdout).toContain("server_restored");
      expect(sentSince(w, since)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "stays stopped across the same instance answering, says how to add the folder again, and is let go only by folders remove, which lists the unsent file",
    async () => {
      const w = await world("rolled-back-lasting");
      const { a, folder } = await followed(w, "rolled-back-lasting");
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      stopped(await a.push());
      // The same instance answers at the address, as it did all along.
      stopped(await a.status());
      stopped(await a.pull());
      stopped(await a.scan());
      const said = await a.statusText();
      const words = said.ok ? said.value : said.refusal.raw;
      for (const step of [
        "can't find changes on the server that this folder sent or received",
        `marfa folders remove ${a.dir}`,
        `mv ${a.dir} ${a.dir}.before-restore`,
        `mkdir ${a.dir}`,
        `cp -Rp ${a.dir}.before-restore/. ${a.dir}/`,
        `rm -r ${a.dir}/.marfa`,
        `marfa folders add ${a.dir} --folder ${folder}`,
        `marfa folders push ${a.dir}`,
      ]) {
        expect(words, step).toContain(step);
      }
      expect(words).not.toContain("\\u{a}");
      for (const step of [1, 2, 3, 4, 5]) {
        expect(words, `step ${String(step)}`).toMatch(
          new RegExp(`^ +${String(step)}\\. `, "m"),
        );
      }
      const removed = value(await a.remove());
      expect(removed).toMatchObject({ removed: true, folder });
      expect(JSON.stringify(removed)).toContain("Note.md");
      expect(files(a.dir)["Note.md"]).toContain("waiting here");
    },
    TIMEOUT,
  );

  it(
    "adds the folder again into an empty directory without overwriting anything, keeping the edit the server lost as a conflicted copy",
    async () => {
      const w = await world("rolled-back-readd");
      const { a, folder, mac: on } = await followed(w, "rolled-back-readd");
      const id = idOf(a);
      writeFileSync(join(a.dir, "Kept.md"), note("Kept", "unchanged"));
      value(await a.push());
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      writeFileSync(
        join(a.dir, "Late.md"),
        note("Late", "made after the image"),
      );
      value(await a.push());
      await w.restore(image);
      stopped(await a.push());
      value(await a.remove());
      const aside = `${a.dir}.before-restore`;
      renameSync(a.dir, aside);
      mkdirSync(a.dir);
      cpSync(aside, a.dir, {
        recursive: true,
        filter: (source) => basename(source) !== ".marfa",
      });
      const again = on.at("A");
      value(await again.add(folder));
      value(await again.push());
      value(await again.push());
      const note_ = await w.client().getItem(id);
      expect(note_.data?.item.properties).toMatchObject({
        body: "before the image\n",
      });
      const listed = await w.client().listItems({ type: "core.note" });
      expect(listed.ok).toBe(true);
      const bodies = listed.data.data.map((item) =>
        String((item.properties as Record<string, unknown>).body),
      );
      expect(bodies, "the edit the server lost").toContain("after the image\n");
      expect(bodies).toContain("made after the image\n");
      expect(bodies.filter((body) => body === "unchanged\n")).toHaveLength(1);
      rmSync(aside, { recursive: true, force: true });
    },
    TIMEOUT,
  );
});

describe("a folder whose server was put back from a copy taken before a reach change", () => {
  it(
    "stops when the server was put back from a copy taken before a reach change, and sends nothing",
    async () => {
      const w = await world("rolled-back-reach");
      const { a } = await followed(w, "rolled-back-reach");
      const image = await sentPastImage(w, a, true);
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on = files(a.dir);
      const since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(a.dir), "the push wrote into the directory").toEqual(on);
    },
    TIMEOUT,
  );

  it(
    "stops when the server was put back from a copy taken with no reach change since, and sends nothing",
    async () => {
      const w = await world("rolled-back-reach-witness");
      const { a } = await followed(w, "rolled-back-reach-witness");
      const image = await sentPastImage(w, a, false);
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on = files(a.dir);
      const since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since)).toEqual([]);
      expect(files(a.dir)).toEqual(on);
    },
    TIMEOUT,
  );

  it(
    "stops a folder whose copy a reach change expired with an edit waiting, when its server was put back from a copy taken before the change, and sends nothing",
    async () => {
      const w = await world("rolled-back-reach-expired");
      const { a } = await followed(w, "rolled-back-reach-expired");
      const image = await sentPastImage(w, a, false);
      await reachMoved(w);
      edit(a, "after the image", "waiting here");
      let since = w.writes.length;
      // The copy expires and is not built again, so the hydration's read of the log finds the restore.
      const found = value(await a.push());
      expect(JSON.stringify(found.catch_up)).toContain("reach_changed");
      expect(found.drain.undelivered).toBe(1);
      expect(sentSince(w, since)).toEqual([]);
      await w.restore(image);
      const on = files(a.dir);
      since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(a.dir)).toEqual(on);
      expect(on["Note.md"]).toContain("waiting here");
    },
    TIMEOUT,
  );

  it(
    "stops a folder whose server lost a write it sent and changed its reach after the restore, and sends nothing",
    async () => {
      const w = await world("rolled-back-reach-write-lost");
      const { a } = await followed(w, "rolled-back-reach-write-lost");
      const other = await w.client().createItem({
        type: "core.note",
        properties: { title: "Other", body: "elsewhere\n" },
      });
      expect(other.ok, JSON.stringify(other.error)).toBe(true);
      value(await a.push());
      const image = await w.original.image();
      // Sent and answered, and never shown back to this folder by a catch-up.
      edit(a, "before the image", "sent after the image");
      value(await a.pushSendOnly());
      await w.restore(image);
      await reachMoved(w);
      edit(a, "sent after the image", "waiting here");
      const since = w.writes.length;
      // With an edit waiting, the check before sending finds the reach moved first.
      const found = value(await a.push());
      expect(JSON.stringify(found.catch_up)).toContain("reach_changed");
      stopped(await a.push());
      expect(sentSince(w, since)).toEqual([]);
      expect(files(a.dir)["Note.md"]).toContain("waiting here");
    },
    TIMEOUT,
  );

  it(
    "ends a watch of the folder started after the server was put back from a copy taken before a reach change, and sends nothing",
    async (context) => {
      const w = await world("rolled-back-reach-watch");
      const { a, mac: on } = await followed(w, "rolled-back-reach-watch");
      const image = await sentPastImage(w, a, true);
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on_disk = files(a.dir);
      const since = w.writes.length;
      const watch = a.watch();
      context.onTestFinished(() => watch.stop());
      await watch.exited();
      expect(watch.stderr + watch.stdout).toContain("server_restored");
      expect(sentSince(w, since), "the watch sent after the restore").toEqual(
        [],
      );
      expect(files(a.dir)).toEqual(on_disk);
      expect(watchEntry(on, a.dir)).toMatchObject({
        watching: false,
        reason: "server_restored",
      });
    },
    TIMEOUT,
  );

  it(
    "stops the folder in a watch of every folder started after the server was put back from a copy taken before a reach change, and sends nothing",
    async (context) => {
      const w = await world("rolled-back-reach-watch-every");
      const { a, mac: on } = await followed(w, "rolled-back-reach-watch-every");
      const image = await sentPastImage(w, a, true);
      await w.restore(image);
      edit(a, "after the image", "waiting here");
      const on_disk = files(a.dir);
      const since = w.writes.length;
      const watch = a.watchEvery();
      context.onTestFinished(() => watch.stop());
      await pollUntil(
        "the watch of every folder to record the folder stopped",
        () =>
          watchEntry(on, a.dir)?.reason === "server_restored" ||
          !watch.running()
            ? true
            : undefined,
        context.signal,
      );
      expect(watchEntry(on, a.dir), watch.stderr).toMatchObject({
        watching: false,
        reason: "server_restored",
      });
      expect(sentSince(w, since), "the watch sent after the restore").toEqual(
        [],
      );
      expect(files(a.dir)).toEqual(on_disk);
    },
    TIMEOUT,
  );
});

/** What the server would answer a write while it is out of reach, so the write waits unanswered. */
const OUT_OF_REACH = {
  status: 503,
  body: { error: { code: "service_unavailable", message: "try again" } },
};

const isWrite = (method: string, path: string): boolean =>
  method === "PATCH" ||
  (method === "POST" && (path === "/items" || path === "/items/bulk"));

const notesNamed = (count: number): string[] =>
  Array.from({ length: count }, (_, at) => `Note ${String(at)}.md`);

/** Has a folder send an edit of `count` notes that an image taken before does not hold, with no catch-up after, and leaves one more edit waiting. */
async function editedPastImage(
  w: World,
  a: CliFolder,
  count: number,
): Promise<string> {
  const names = notesNamed(count);
  for (const name of names) {
    writeFileSync(join(a.dir, name), note(name.slice(0, -3), "as first sent"));
  }
  value(await a.push());
  const image = await w.original.image();
  for (const name of names) {
    const path = join(a.dir, name);
    writeFileSync(
      path,
      readFileSync(path, "utf8").replace("as first sent", "after the image"),
    );
  }
  expect(value(await a.pushSendOnly()).drain.answered).toBe(count);
  edit(a, "before the image", "waiting here");
  return image;
}

describe("a folder whose server is put back after a restore check passed and nothing was answered", () => {
  // Few answered writes are read a row at a time, and many from the log.
  it.each([3, 15])(
    "stops at the next push with %s edits the server lost, and sends nothing",
    async (count) => {
      const w = await world(`checked-then-restored-${String(count)}`);
      const { a } = await followed(w, `checked-then-restored-${String(count)}`);
      const image = await editedPastImage(w, a, count);
      const asked = w.sent.length;
      w.answerInstead((method, path) =>
        isWrite(method, path) ? OUT_OF_REACH : undefined,
      );
      const unanswered = value(await a.pushSendOnly());
      expect(unanswered.drain).toMatchObject({ answered: 0, undelivered: 1 });
      // The witness: the run made its check, which passed, before the write it sent.
      const made = w.sent.slice(asked);
      const check = made.findIndex((line) => line.startsWith("GET /events"));
      expect(check).toBeGreaterThan(-1);
      expect(
        made.findIndex((line) => /^(PATCH|POST) \/items/.test(line)),
      ).toBeGreaterThan(check);

      await w.restore(image);
      w.answerInstead(() => undefined);
      const since = w.writes.length;
      stopped(await a.pushSendOnly());
      expect(sentSince(w, since)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "stops after the wait of one push, where the server was put back while it waited, and sends nothing",
    async (context) => {
      const w = await world("restored-during-wait");
      const { a } = await followed(w, "restored-during-wait");
      const image = await editedPastImage(w, a, 3);
      const LIMITED = {
        status: 429,
        body: { error: { code: "rate_limited", message: "Too many requests" } },
        headers: { "retry-after": "1" },
      };
      w.answerInstead((method, path) =>
        isWrite(method, path) ? LIMITED : undefined,
      );
      const push = a.hold(["folders", "push", a.dir, "--send-only"]);
      context.onTestFinished(() => push.stop());
      await vi.waitFor(
        () => expect(push.stderr).toContain("limiting requests; waiting"),
        { timeout: 60_000, interval: 20 },
      );
      const since = w.writes.length;
      // Every request of the turns after the wait stands until the server is back.
      const restored = w.restore(image);
      w.answerInstead(async () => {
        await restored;
        return undefined;
      });
      await restored;
      await push.exited();
      expect(push.exitCode(), push.stderr).toBe(4);
      expect(push.stderr + push.stdout).toContain("server_restored");
      expect(sentSince(w, since)).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("a restore check that outlasts one opening of its stream", () => {
  /** A folder with 12 answered edits its copy has taken no event of, and one more edit waiting. */
  async function waiting(label: string) {
    const w = await world(label);
    const { a } = await followed(w, label);
    const image = await editedPastImage(w, a, 12);
    return { w, a, image, since: w.sent.length };
  }
  const openings = (w: World, since: number): string[] =>
    w.sent.slice(since).filter((line) => line === "GET /events");

  it(
    "opens the stream again from the last event it read until each edit is shown, and reads none alone",
    async () => {
      const { w, a, since } = await waiting("check-opens-again");
      w.cutStreams(5);
      const pushed = await withFault("whole-stream=500", () =>
        a.pushSendOnly(),
      );
      expect(value(pushed)).toMatchObject({ exit: 0, drain: { answered: 1 } });
      expect(openings(w, since).length).toBeGreaterThan(2);
      const read = w.sent
        .slice(since)
        .filter((line) => /^GET \/items\//.test(line));
      expect(read, "more than the read after the edit it sent").toEqual([
        `GET /items/${idOf(a)}`,
      ]);
    },
    TIMEOUT,
  );

  it(
    "stops where the server was put back to before the edits and its log has grown past them",
    async () => {
      const { w, a, image } = await waiting("check-opens-again-restored");
      await w.restore(image);
      await editedElsewhere(w, idOf(a, "Note 0.md"), 20);
      w.cutStreams(5);
      const since = w.writes.length;
      stopped(await withFault("whole-stream=500", () => a.pushSendOnly()));
      expect(sentSince(w, since)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "ends after three openings in a row with no new event, says so, and sends nothing",
    async () => {
      const { w, a, since } = await waiting("check-gives-up");
      w.cutStreams(0);
      const wrote = w.writes.length;
      const pushed = value(
        await withFault("whole-stream=500", () => a.pushSendOnly()),
      );
      expect(pushed.exit).toBe(3);
      expect(pushed.drain.unavailable).toContain("no new event in 3 openings");
      expect(openings(w, since)).toHaveLength(3);
      expect(sentSince(w, wrote)).toEqual([]);
    },
    TIMEOUT,
  );
});

/** Has the folder send an edit the server answers, with the read of the item and the event stream refused after it. */
async function sentUnread(
  w: World,
  a: CliFolder,
  from: string,
  to: string,
): Promise<void> {
  const id = idOf(a);
  edit(a, from, to);
  let answered = false;
  // The check before the send passes, and what follows the write's answer is refused.
  w.answerInstead((method, path) => {
    answered ||= isWrite(method, path);
    return answered &&
      method === "GET" &&
      (path === `/items/${id}` || path === "/events")
      ? OUT_OF_REACH
      : undefined;
  });
  const pushed = value(await a.push());
  expect(pushed.exit).toBe(3);
  expect(pushed.drain.answered).toBe(1);
  expect(pushed.pull).toBeNull();
  expect(files(a.dir)["Note.md"]).toContain(to);
}

async function bodyOnServer(w: World, id: string): Promise<unknown> {
  return (await w.client().getItem(id)).data?.item.properties.body;
}

describe("a folder that still owes the read of an edit the server answered", () => {
  it(
    "judges and writes no file until it has read the edit back, and then goes on",
    async () => {
      const w = await world("owed-read");
      const { a } = await followed(w, "owed-read");
      const id = idOf(a);
      await sentUnread(w, a, "before the image", "sent and not read");
      for (const refused of [await a.pull(), await a.scan()]) {
        expect(refused.ok ? "" : refused.refusal.raw).toContain(
          "own_write_unread",
        );
      }
      // Saved again before the read: with the server out of reach it is left, and with it back it is an edit of the same note.
      edit(a, "sent and not read", "saved again");
      const unreached = value(await a.push());
      expect([unreached.exit, unreached.scan.updated]).toEqual([3, 0]);
      expect(unreached.drain.unavailable).toContain("503");
      expect(unreached.pull).toBeNull();
      w.answerInstead(() => undefined);
      expect(value(await a.push()).exit).toBe(0);
      expect(await bodyOnServer(w, id)).toBe("saved again\n");
      expect(Object.keys(files(a.dir))).toEqual(["Note.md"]);
      expect(files(a.dir)["Note.md"]).toContain("saved again");
    },
    TIMEOUT,
  );

  const AFTER = [
    ["push"],
    ["pull"],
    ["watch"],
    ["push --send-only", "pull"],
    ["hydrate", "pull"],
    ["hydrate", "push"],
    ["hydrate", "watch"],
  ] as const;
  // Where the reach moved after the image, the copy is filled again by itself; `hydrate` fills it by hand.
  const TABLE = AFTER.flatMap((steps) =>
    ["same", "moved"].map((reach) => [steps.join(" then "), reach] as const),
  );
  it.each(TABLE)(
    "stops at %s, with the key's reach %s, where the server was put back to before the edit, and keeps the edit",
    async (steps, reach) => {
      const w = await world("owed-read-restored");
      const { a } = await followed(w, "owed-read-restored");
      const image = await w.original.image();
      if (reach === "moved") {
        await reachMoved(w);
        value(await a.push());
        value(await a.push());
      }
      await sentUnread(w, a, "before the image", "after the image");
      await w.restore(image);
      w.answerInstead(() => undefined);
      const since = w.writes.length;
      let said = "";
      for (const step of steps.split(" then ")) {
        if (step === "watch") {
          const watch = a.watch();
          await watch.exited();
          said = watch.stderr + watch.stdout;
          continue;
        }
        const ran: Outcome<unknown> = await (step === "push"
          ? a.push()
          : step === "pull"
            ? a.pullCatchingUp()
            : step === "hydrate"
              ? a.hydrate()
              : a.pushSendOnly());
        said = ran.ok ? "" : ran.refusal.raw;
      }
      expect(said).toContain("server_restored");
      expect(sentSince(w, since)).toEqual([]);
      expect(files(a.dir)["Note.md"]).toContain("after the image");
    },
    TIMEOUT,
  );

  /** Runs a step, and answers whether it stopped the folder. */
  async function stops(a: CliFolder, step: string): Promise<boolean> {
    const ran: Outcome<unknown> = await (step === "push"
      ? a.push()
      : step === "pull"
        ? a.pullCatchingUp()
        : a.hydrate());
    const raw = ran.ok ? "" : ran.refusal.raw;
    if (!raw.includes("server_restored")) value(ran);
    return !ran.ok;
  }

  // One edit takes the restored note to the version of the folder's own edit, and two take it past.
  it.each([
    ["hydrate", "same", 1],
    ["hydrate", "same", 2],
    ["push", "moved", 1],
    ["pull", "moved", 2],
  ] as const)(
    "stops at %s, with the key's reach %s, where another client then edited the note %s times on the server put back, and keeps the edit",
    async (step, reach, edits) => {
      const w = await world("owed-read-hidden");
      const { a } = await followed(w, "owed-read-hidden");
      const image = await w.original.image();
      if (reach === "moved") {
        await reachMoved(w);
        value(await a.push());
        value(await a.push());
      }
      await sentUnread(w, a, "before the image", "after the image");
      await w.restore(image);
      w.answerInstead(() => undefined);
      await editedElsewhere(w, idOf(a), edits);
      const since = w.writes.length;
      expect(await stops(a, step)).toBe(true);
      stopped(await a.pullCatchingUp());
      expect(sentSince(w, since)).toEqual([]);
      expect(files(a.dir)["Note.md"]).toContain("after the image");
    },
    TIMEOUT,
  );

  /** Another client edits each note four times, and the server then thins every version of it but the last it left. */
  async function thinned(w: World, ...ids: string[]): Promise<void> {
    for (const id of ids) await editedElsewhere(w, id, 4);
    const config = (await w.operator().getConfig()).data as Record<
      string,
      unknown
    >;
    const set = await w
      .operator()
      .updateConfig({ ...config, version_max_versions: 1 });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    await runJob(w.operator(), "version-thinning", AbortSignal.timeout(30_000));
    for (const id of ids) {
      const left = await w.client().getVersions(id);
      expect(left.data.data).toHaveLength(1);
    }
  }

  it.each(["edited", "thinned"])(
    "takes another client's edit through a refill of a server not put back, where the note's history is then %s",
    async (history) => {
      const w = await world("owed-read-goes-on");
      const { a } = await followed(w, "owed-read-goes-on");
      const id = idOf(a);
      await sentUnread(w, a, "before the image", "the folder's edit");
      w.answerInstead(() => undefined);
      await (history === "thinned"
        ? thinned(w, id)
        : editedElsewhere(w, id, 4));
      expect(await stops(a, "hydrate")).toBe(false);
      value(await a.pullCatchingUp());
      expect(files(a.dir)).toEqual({
        "Note.md": expect.stringContaining("theirs 3") as string,
      });
      expect(value(await a.push()).exit).toBe(0);
      const listed = await w.client().listItems({ type: "core.note" });
      expect(listed.data.data).toHaveLength(1);
    },
    TIMEOUT,
  );

  it.each(["hydrate", "pull"])(
    "writes no other text over an edit that neither the thinned history nor the log shows at %s, and keeps it as a conflicted copy",
    async (step) => {
      const w = await world("owed-read-thinned");
      const { a } = await followed(w, "owed-read-thinned");
      const id = idOf(a);
      const image = await w.original.image();
      await sentUnread(w, a, "before the image", "after the image");
      await w.restore(image);
      w.answerInstead(() => undefined);
      await thinned(w, id);
      expect(await stops(a, step)).toBe(false);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain("after the image");
      value(await a.push());
      value(await a.push());
      const texts = Object.values(files(a.dir)).join("\n");
      expect(texts).toContain("after the image");
      expect(texts).toContain("theirs 3");
      expect(await bodyOnServer(w, id)).toBe("theirs 3\n");
      const listed = await w.client().listItems({ type: "core.note" });
      expect(
        listed.data.data.map(
          (item) => (item.properties as Record<string, unknown>).body,
        ),
      ).toContain("after the image\n");
    },
    TIMEOUT,
  );

  const ownerOf = (w: World): MarfaClient =>
    new MarfaClient({ baseUrl: w.upstream(), controlSocket: w.socket() });

  // Few answered writes are read a row at a time before a send, and many from the log.
  it.each([3, 12])(
    "writes no other text over any of %s edits that the thinned history does not show, where a send came first",
    async (count) => {
      const w = await world(`send-first-thinned-${String(count)}`);
      const { a } = await followed(w, `send-first-thinned-${String(count)}`);
      const image = await editedPastImage(w, a, count);
      const names = notesNamed(count);
      await w.restore(image);
      await thinned(w, ...names.map((name) => idOf(a, name)));
      expect(value(await a.pushSendOnly()).drain.answered).toBe(1);
      value(await a.pullCatchingUp());
      const held = files(a.dir);
      expect(
        names.filter((name) => !held[name]?.includes("after the image")),
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "writes no other text over an edit at a refill where another client purged the note, the owner restored an archive from before the edit and the history was thinned",
    async () => {
      const w = await world("owed-read-purged");
      const { a } = await followed(w, "owed-read-purged");
      const id = idOf(a);
      const owner = ownerOf(w);
      const archive = await w.client().exportArchive();
      await sentUnread(w, a, "before the image", "after the archive");
      w.answerInstead(() => undefined);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      expect((await owner.purgeItem(id, { version: 2 })).ok).toBe(true);
      const restored = await owner.restoreArchive(archive.data);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      await thinned(w, id);
      expect(await stops(a, "hydrate")).toBe(false);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain("after the archive");
    },
    TIMEOUT,
  );

  // An archive that holds the edit is the witness that the event alone stops nothing.
  it.each([
    ["before", true],
    ["after", false],
  ] as const)(
    "judges an edit at the pull that takes the note back, where a refill found the note purged and the owner then restored an archive from %s the edit",
    async (taken, stops) => {
      const w = await world("owed-read-back");
      const { a } = await followed(w, "owed-read-back");
      const id = idOf(a);
      const owner = ownerOf(w);
      const before = await w.client().exportArchive();
      await sentUnread(w, a, "before the image", "the folder's edit");
      w.answerInstead(() => undefined);
      const after = await w.client().exportArchive();
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      expect((await owner.purgeItem(id, { version: 2 })).ok).toBe(true);
      value(await a.hydrate());
      value(await a.push());
      const archive = taken === "before" ? before : after;
      const restored = await owner.restoreArchive(archive.data);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      await editedElsewhere(w, id, 2);
      const pulled = await a.pullCatchingUp();
      if (stops) stopped(pulled);
      else value(pulled);
      expect(files(a.dir)["Note.md"]).toContain(
        stops ? "the folder's edit" : "theirs 1",
      );
    },
    TIMEOUT,
  );

  it(
    "stops at the push that brings the note back, where the key lost its reach of notes after the server was put back",
    async () => {
      const w = await world("owed-read-reach");
      const made = await w.client().createFolder({
        title: "owed-read-reach",
        query: {},
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const a = mac(w, "owed-read-reach").at("A");
      value(await a.add(made.data.item.id));
      writeFileSync(join(a.dir, "Note.md"), note("Note", "before the image"));
      value(await a.push());
      const id = idOf(a);
      const image = await w.original.image();
      await sentUnread(w, a, "before the image", "after the image");
      await w.restore(image);
      w.answerInstead(() => undefined);
      await editedElsewhere(w, id, 2);
      const key = (await w.client().getCurrentKey()).data;
      const reads = async (notes: "none" | "write"): Promise<void> => {
        const set = await ownerOf(w).updateKey(key.id, {
          type_permissions: { ...key.type_permissions, "core.note": notes },
        });
        expect(set.ok, JSON.stringify(set.error)).toBe(true);
      };
      await reads("none");
      expect((await w.client().getItem(id)).status).toBe(404);
      expect(await stops(a, "hydrate")).toBe(false);
      value(await a.push());
      expect(files(a.dir)["Note.md"]).toContain("after the image");
      await reads("write");
      expect(await stops(a, "push")).toBe(true);
      expect(files(a.dir)["Note.md"]).toContain("after the image");
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second run against the same image could not undo.
  it.for(["push", "hydrate"])(
    "writes no other text over an edit the folder read back at %s, where the log then aged past it and the history was thinned",
    { retry: 0, timeout: TIMEOUT },
    async (step, { signal }) => {
      const w = await world("shown-edit-aged");
      const { a } = await followed(w, "shown-edit-aged");
      const id = idOf(a);
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      expect(cursor).toBeDefined();
      await w.restore(image);
      await thinned(w, id);
      await editedElsewhere(w, id, 2);
      await ageLogPast(w, image, cursor!, signal);
      expect(await stops(a, step)).toBe(false);
      const texts = (): string => Object.values(files(a.dir)).join("\n");
      value(await a.pullCatchingUp());
      expect(texts()).toContain("after the image");
      value(await a.push());
      value(await a.push());
      expect(texts()).toContain("after the image");
      expect(texts()).toContain("theirs 1");
    },
  );

  it(
    "stops at a refill that starts afresh, where a cut one had found the edit held, the server was then put back to before it and its log aged",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("judged-then-restored");
      const { a } = await followed(w, "judged-then-restored");
      const other = join(a.dir, "Other.md");
      writeFileSync(other, note("Other", "as first sent"));
      value(await a.push());
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      const [id, cut] = [idOf(a), idOf(a, "Other.md")];
      const text = readFileSync(other, "utf8");
      writeFileSync(other, text.replace("as first sent", "the server's too"));
      value(await a.pushSendOnly());
      await editedElsewhere(w, cut, 1);
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.pushSendOnly());
      await editedElsewhere(w, id, 1);
      // After it lists the notes, the refill replays the log and then reads it for its edits. Without that, it reads each history, the older note's first.
      let logs = Number.NaN;
      const read: string[] = [];
      w.answerInstead((_, path) => {
        if (path === "/items") logs = 0;
        if (path === "/events") logs += 1;
        if (path.endsWith("/versions")) read.push(path);
        return (path === "/events" && logs === 2) ||
          path === `/items/${cut}/versions`
          ? OUT_OF_REACH
          : undefined;
      });
      expect((await a.hydrate()).ok).toBe(false);
      expect(read[0]).toBe(`/items/${id}/versions`);
      w.answerInstead(() => undefined);
      await w.restore(image);
      await editedElsewhere(w, id, 12);
      // Past the refill's own cursor, which is within the few events since the push.
      await ageLogPast(w, image, String(Number(cursor) + 6), signal);
      expect(await stops(a, "hydrate")).toBe(true);
      expect(files(a.dir)["Note.md"]).toContain("after the image");
    },
  );

  /** Another client purges the note. */
  async function purged(w: World, id: string): Promise<void> {
    expect((await w.client().deleteItem(id)).ok).toBe(true);
    const version = (await w.client().getItem(id, "any")).data?.item.version;
    expect((await ownerOf(w).purgeItem(id, { version })).ok).toBe(true);
  }

  /** The owner restores the archive, and another client edits the note twice, past the version the folder's file has. */
  async function broughtBack(
    w: World,
    id: string,
    archive: Uint8Array,
  ): Promise<void> {
    const restored = await ownerOf(w).restoreArchive(archive);
    expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
    await editedElsewhere(w, id, 2);
  }

  /** Runs each step, and answers what the last one said. */
  async function ran(a: CliFolder, steps: string): Promise<string> {
    let said = "";
    for (const step of steps.split(" then ")) {
      if (step === "watch") {
        const watch = a.watch();
        await watch.exited();
        said = watch.stderr + watch.stdout;
        continue;
      }
      const answer: Outcome<unknown> = await (step === "push"
        ? a.push()
        : step === "pull"
          ? a.pullCatchingUp()
          : step === "hydrate"
            ? a.hydrate()
            : a.pushSendOnly());
      said = answer.ok ? "" : answer.refusal.raw;
    }
    return said;
  }

  const histories = (w: World, id: string): number =>
    w.sent.filter((line) => line === `GET /items/${id}/versions`).length;

  it.each([
    ["pull", "same"],
    ["push", "same"],
    ["watch", "same"],
    ["push then push", "moved"],
  ] as const)(
    "stops at %s, with the key's reach %s, where an archive from before an edit the folder had read back brought the purged note back, and keeps the edit",
    async (steps, reach) => {
      const w = await world("read-back-purged");
      const { a } = await followed(w, "read-back-purged");
      const archive = await w.client().exportArchive();
      edit(a, "before the image", "after the archive");
      value(await a.push());
      value(await a.push());
      await purged(w, idOf(a));
      await broughtBack(w, idOf(a), archive.data);
      if (reach === "moved") await reachMoved(w);
      expect(await ran(a, steps)).toContain("server_restored");
      expect(files(a.dir)["Note.md"]).toContain("after the archive");
    },
    TIMEOUT,
  );

  it(
    "stops at a push that sends a tag and then cannot catch up, where an archive from before an edit the folder had read back brought the purged note back, and keeps the edit",
    async () => {
      const w = await world("read-back-ahead");
      const { a } = await followed(w, "read-back-ahead");
      const archive = await w.client().exportArchive();
      edit(a, "before the image", "after the archive");
      value(await a.push());
      value(await a.push());
      await purged(w, idOf(a));
      await broughtBack(w, idOf(a), archive.data);
      edit(a, "title: Note", "title: Note\ntags: [red]");
      let tagged = false;
      w.answerInstead((method, path) => {
        tagged ||= method !== "GET" && path.includes("/tags");
        return tagged && path === "/events" ? OUT_OF_REACH : undefined;
      });
      expect(await ran(a, "push")).toContain("server_restored");
      expect(tagged, "the push sent no tag").toBe(true);
      expect(files(a.dir)["Note.md"]).toContain("after the archive");
    },
    TIMEOUT,
  );

  it(
    "takes another client's edit after one question, where an archive that holds the folder's edit brought the purged note back",
    async () => {
      const w = await world("read-back-kept");
      const { a } = await followed(w, "read-back-kept");
      const id = idOf(a);
      edit(a, "before the image", "in the archive");
      value(await a.push());
      value(await a.push());
      const archive = await w.client().exportArchive();
      await purged(w, id);
      await broughtBack(w, id, archive.data);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain("theirs 1");
      value(await a.push());
      expect(histories(w, id)).toBe(1);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit the folder had read back as a conflicted copy, where an archive from before it brought the purged note back and the history was thinned",
    async () => {
      const w = await world("read-back-thinned");
      const { a } = await followed(w, "read-back-thinned");
      const id = idOf(a);
      const archive = await w.client().exportArchive();
      edit(a, "before the image", "after the archive");
      value(await a.push());
      value(await a.push());
      await purged(w, id);
      await broughtBack(w, id, archive.data);
      await thinned(w, id);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain("after the archive");
      value(await a.push());
      value(await a.push());
      const texts = Object.values(files(a.dir)).join("\n");
      expect(texts).toContain("after the archive");
      expect(texts).toContain("theirs 3");
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second run against the same image could not undo.
  it.for(["push", "push --send-only then pull", "watch"])(
    "stops at %s, where a tag is sent first and the log had aged past an edit the folder had read back, and keeps the edit",
    { retry: 0, timeout: TIMEOUT },
    async (steps, { signal }) => {
      const w = await world("read-back-aged");
      const { a } = await followed(w, "read-back-aged");
      const image = await w.original.image();
      edit(a, "before the image", "after the image");
      value(await a.push());
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      expect(cursor).toBeDefined();
      await w.restore(image);
      await editedElsewhere(w, idOf(a), 3);
      await ageLogPast(w, image, cursor!, signal);
      edit(a, "title: Note", "title: Note\ntags: [red]");
      expect(await ran(a, steps)).toContain("server_restored");
      expect(files(a.dir)["Note.md"]).toContain("after the image");
    },
  );

  // The clock moves on and the log loses events, which a second run could not undo.
  it(
    "leaves a file until the server answers for its history, and then takes another client's edit, where the log aged and the server was not put back",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("aged-goes-on");
      const { a } = await followed(w, "aged-goes-on");
      const id = idOf(a);
      // The folder's own last edit is asked about by the fill itself, and the file shows a later one.
      const theirs = await w.client().updateItem(id, {
        properties: { body: "theirs, and in the folder\n" },
        version: 1,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      expect(cursor).toBeDefined();
      await editedElsewhere(w, id, 2);
      await ageLogPast(w, w.original.stateDir, cursor!, signal);
      const on = files(a.dir)["Note.md"];
      w.answerInstead((_, path) =>
        path.endsWith("/versions") ? OUT_OF_REACH : undefined,
      );
      const left = value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toBe(on);
      expect(left.flagged).toContainEqual(
        expect.objectContaining({ path: "Note.md", flag: "unwritten" }),
      );
      w.answerInstead(() => undefined);
      const before = histories(w, id);
      value(await a.pullCatchingUp());
      value(await a.push());
      expect(histories(w, id) - before).toBe(1);
      expect(files(a.dir)["Note.md"]).toContain("theirs 1");
      const listed = await w.client().listItems({ type: "core.note" });
      expect(
        listed.data.data.filter((item) => item.properties.title === "Note"),
      ).toHaveLength(1);
    },
  );

  const TAKEN = "taken from another client";

  /** The folder writes another client's edit of the note into its file, and answers its place in the log. A receipt of the folder's own edit would have the refill itself ask about the note. */
  async function takenIn(w: World, a: CliFolder): Promise<string> {
    const edited = await w.client().updateItem(idOf(a), {
      properties: { body: `${TAKEN}\n` },
      version: 1,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    value(await a.push());
    expect(files(a.dir)["Note.md"]).toContain(TAKEN);
    return placeOf(a);
  }

  async function placeOf(a: CliFolder): Promise<string> {
    const cursor = value(await a.push()).catch_up.caught_up?.cursor;
    expect(cursor).toBeDefined();
    return cursor!;
  }

  // The clock moves on and the log loses events, which a second run could not undo.
  // A note written before the text is the witness that only a later one shows what the server kept.
  it.for(["later", "earlier"])(
    "takes another client's edit of a note whose history was thinned while the log aged only where a note the server wrote %s than the text in the file stands as it was",
    { retry: 0, timeout: TIMEOUT },
    async (written, { signal }) => {
      const w = await world(`thinned-beside-${written}`);
      const { a } = await followed(w, `thinned-beside-${written}`);
      const id = idOf(a);
      const idle = (): void => {
        writeFileSync(join(a.dir, "Idle.md"), note("Idle", "left alone"));
      };
      if (written === "earlier") {
        idle();
        value(await a.push());
      }
      let cursor = await takenIn(w, a);
      if (written === "later") {
        idle();
        value(await a.push());
        cursor = await placeOf(a);
      }
      await thinned(w, id);
      await ageLogPast(w, w.original.stateDir, cursor, signal);
      value(await a.pullCatchingUp());
      value(await a.push());
      value(await a.push());
      const texts = Object.values(files(a.dir));
      expect(texts.join("\n")).toContain("theirs 3");
      expect(texts.filter((text) => text.includes(TAKEN))).toHaveLength(
        written === "later" ? 0 : 1,
      );
    },
  );

  // The clock moves on and the log loses events, which a second run could not undo.
  it.for(["tags", "edits"])(
    "keeps the text in a file as a conflicted copy, where the folder first %s another note on a server put back to before that text, whose log aged and whose history was thinned",
    { retry: 0, timeout: TIMEOUT },
    async (first, { signal }) => {
      const w = await world(`sent-beside-${first}`);
      const { a } = await followed(w, `sent-beside-${first}`);
      const id = idOf(a);
      const other = join(a.dir, "Other.md");
      writeFileSync(other, note("Other", "other"));
      value(await a.push());
      value(await a.push());
      const image = await w.original.image();
      const cursor = await takenIn(w, a);
      await w.restore(image);
      await thinned(w, id);
      await ageLogPast(w, image, cursor, signal);
      const text = readFileSync(other, "utf8");
      writeFileSync(
        other,
        first === "tags"
          ? text.replace("title: Other", "title: Other\ntags: [red]")
          : text.replace("\nother\n", "\nother, edited\n"),
      );
      expect(value(await a.push()).drain.answered).toBeGreaterThan(0);
      value(await a.push());
      value(await a.push());
      const texts = Object.values(files(a.dir)).join("\n");
      expect(texts).toContain(TAKEN);
      expect(texts).toContain("theirs 3");
    },
  );

  /** Ages the log until it begins with the event after `cursor`, which another client's edits of the note write. */
  async function loggedAfter(
    w: World,
    state: string,
    cursor: string,
    id: string,
    signal: AbortSignal,
  ): Promise<void> {
    const config = (await w.operator().getConfig()).data as Record<
      string,
      unknown
    >;
    const set = await w
      .operator()
      .updateConfig({ ...config, event_log_retention_days: 1 });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    await advanceClock(state, 2 * DAY_MS);
    await editedElsewhere(w, id, 3);
    const next = String(Number(cursor) + 1);
    // The cleanup keeps an event until the webhook sender has passed it.
    await pollUntil(
      `the log to begin at ${next}`,
      async () => {
        await runJob(w.operator(), "event-log-cleanup", signal);
        const { events } = await withStream(
          w.upstream(),
          w.original.workingKey,
          { lastEventId: "1" },
          (stream) =>
            collectUntil(
              stream,
              (seen) =>
                seen.some((e) =>
                  ["catchup_too_old", "stream_live"].includes(e.event),
                ),
              "the oldest event the log holds",
              signal,
            ),
        );
        const tooOld = events.find((e) => e.event === "catchup_too_old");
        const oldest = tooOld?.data as { min_retained_id?: string } | undefined;
        return oldest?.min_retained_id === next || undefined;
      },
      signal,
    );
  }

  // The clock moves on and the log loses events, which a second run could not undo.
  it.for([
    ["stops", "pull", "same", "put back to before that text"],
    ["stops", "watch", "same", "put back to before that text"],
    ["stops", "hydrate then pull", "same", "put back to before that text"],
    ["stops", "push then push", "moved", "put back to before that text"],
    ["goes on", "pull", "same", "not put back"],
  ] as const)(
    "%s at %s, with the key's reach %s, where the log let go of the event that gave the folder its text and still holds the next one, on a server %s",
    { retry: 0, timeout: TIMEOUT },
    async ([outcome, steps, reach], { signal }) => {
      const w = await world("log-after-last");
      const { a } = await followed(w, "log-after-last");
      const id = idOf(a);
      const before = Number(await placeOf(a));
      const image = await w.original.image();
      const cursor = await takenIn(w, a);
      let state = w.original.stateDir;
      if (outcome === "stops") {
        await w.restore(image);
        state = image;
        // As many events as the server lost, so that its log goes on from the folder's last one.
        for (let lost = Number(cursor) - before; lost > 0; lost -= 1) {
          const made = await w.client().createItem({
            type: "core.note",
            properties: { title: `Made ${String(lost)}` },
          });
          expect(made.ok, JSON.stringify(made.error)).toBe(true);
        }
      }
      await loggedAfter(w, state, cursor, id, signal);
      w.unprovenAt(cursor);
      if (reach === "moved") await reachMoved(w);
      const fills = (): number =>
        w.sent.filter((line) => line === "GET /items").length;
      const filled = fills();
      const said = await ran(a, steps);
      if (outcome === "stops") {
        expect(said).toContain("server_restored");
        expect(files(a.dir)["Note.md"]).toContain(TAKEN);
        return;
      }
      expect(said).toBe("");
      expect(files(a.dir)["Note.md"]).toContain("theirs 2");
      expect(fills() - filled).toBe(1);
      expect(await ran(a, "pull then push")).toBe("");
      expect(fills() - filled).toBe(1);
    },
  );

  // The clock moves on and the log loses events, which a second run could not undo.
  it(
    "removes the file of a note another client edited and moved to the bin while the log aged, and makes no copy of it",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("binned-in-gap");
      const { a } = await followed(w, "binned-in-gap");
      const id = idOf(a);
      const cursor = await takenIn(w, a);
      await editedElsewhere(w, id, 2);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      await ageLogPast(w, w.original.stateDir, cursor, signal);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toBeUndefined();
      value(await a.push());
      value(await a.push());
      expect(Object.values(files(a.dir)).join("\n")).not.toContain(TAKEN);
    },
  );

  // The clock moves on and the log loses events, which a second run could not undo.
  it(
    "stops at the pull that takes a note back, where the log aged past its purge and the owner then restored an archive from before the text in the file, and keeps the text",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("purged-in-gap");
      const { a } = await followed(w, "purged-in-gap");
      const id = idOf(a);
      const archive = await w.client().exportArchive();
      const cursor = await takenIn(w, a);
      await purged(w, id);
      await ageLogPast(w, w.original.stateDir, cursor, signal);
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain(TAKEN);
      await broughtBack(w, id, archive.data);
      expect(await ran(a, "pull")).toContain("server_restored");
      expect(files(a.dir)["Note.md"]).toContain(TAKEN);
    },
  );
});

describe("a folder whose server did not go back", () => {
  it(
    "goes on after its server restarts on the same data",
    async () => {
      const w = await world("not-rolled-back-restart");
      const { a } = await followed(w, "not-rolled-back-restart");
      edit(a, "before the image", "before the restart");
      value(await a.push());
      // An image taken now holds everything: booting it is a restart on the same data.
      await w.restore(await w.original.image());
      edit(a, "before the restart", "after the restart");
      value(await a.push());
      const id = idOf(a);
      expect(
        (await w.client().getItem(id)).data?.item.properties,
      ).toMatchObject({ body: "after the restart\n" });
    },
    TIMEOUT,
  );

  it(
    "goes on after another client moves a note this folder wrote to the bin and purges it",
    async () => {
      const w = await world("not-rolled-back-purge");
      const { a } = await followed(w, "not-rolled-back-purge");
      writeFileSync(join(a.dir, "Gone.md"), note("Gone", "soon purged"));
      value(await a.push());
      const gone = idOf(a, "Gone.md");
      const trashed = await w.client().deleteItem(gone);
      expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);
      const purged = await w.client().purgeItem(gone);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
      edit(a, "before the image", "after the purge");
      value(await a.push());
      expect(
        (await w.client().getItem(idOf(a))).data?.item.properties,
      ).toMatchObject({ body: "after the purge\n" });
    },
    TIMEOUT,
  );

  // The clock moves on and the log loses events, which a second run could not undo.
  it(
    "goes on at a pull after another client purged a note the folder had edited, where a link to it waits and the log aged past the purge, and keeps the text",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("purged-aged-linked");
      const { a } = await followed(w, "purged-aged-linked");
      const id = idOf(a);
      writeFileSync(join(a.dir, "Other.md"), note("Other", "beside it"));
      value(await a.push());
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      expect(cursor).toBeDefined();
      edit(a, "before the image", "sent, and then purged");
      writeFileSync(
        join(a.dir, "Other.md"),
        files(a.dir)["Other.md"]!.replace(
          "title: Other",
          'title: Other\nreferences:\n  - "[[Note]]"',
        ),
      );
      // The server takes the edit, and nothing after it: the copy keeps the note as it was before, and the link waits.
      let sent = false;
      w.answerInstead((method, path) => {
        if (sent) return OUT_OF_REACH;
        sent = method === "PATCH" && path === `/items/${id}`;
        return undefined;
      });
      value(await a.push());
      w.answerInstead(() => undefined);
      const held = await w.client().getItem(id);
      expect(held.data?.item.version, "the witness: the edit arrived").toBe(2);
      const trashed = await w.client().deleteItem(id);
      expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);
      const purged = await w.client().purgeItem(id);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
      await ageLogPast(w, w.original.stateDir, cursor!, signal);
      await w.client().updateItem(idOf(a, "Other.md"), {
        properties: { body: "theirs, beside it\n" },
        version: 1,
      });

      const pulled = value(await a.pullCatchingUp());
      expect(pulled.flagged).toEqual([
        expect.objectContaining({ path: "Note.md", flag: "unwritten" }),
      ]);
      expect(files(a.dir)["Note.md"]).toContain("sent, and then purged");
      expect(files(a.dir)["Other.md"]).toContain("theirs, beside it");
      value(await a.push());
      value(await a.pullCatchingUp());
      expect(files(a.dir)["Note.md"]).toContain("sent, and then purged");
    },
  );

  it(
    "goes on after a person releases a picture's change that Marfa had set aside, and sends the change",
    async () => {
      const w = await world("released-picture");
      const made = await w.client().createFolder({
        title: "released-picture",
        query: { types: ["core.note", "core.file.image"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const a = mac(w, "released-picture").at("A");
      value(await a.add(made.data.item.id));
      writeFileSync(join(a.dir, "Pic.png"), png(8, 8, 1));
      value(await a.push());
      value(await a.push());
      const pictures = async () =>
        (await w.client().listItems({ type: "core.file.image" })).data.data;
      const [before] = await pictures();
      expect(before?.version).toBe(1);
      writeFileSync(join(a.dir, "Pic.png"), png(8, 8, 2));
      // Five answers the device cannot read set the upload aside, and the change that waits for it.
      w.answerInstead((method, path) =>
        method === "POST" && path === "/blobs"
          ? { status: 200, body: { unreadable: true } }
          : undefined,
      );
      for (let push = 0; push < 5; push += 1) value(await a.push());
      w.answerInstead(() => undefined);
      const aside = value(await a.device().queue()).filter(
        (write) => write.verdict === "dead",
      );
      expect(aside.map((write) => write.kind)).toEqual(["upload_blob"]);
      value(await a.device().release({ id: aside[0]!.id }));

      value(await a.pullCatchingUp());
      value(await a.push());
      value(await a.push());
      const [after] = await pictures();
      expect(after).toMatchObject({ id: before!.id, version: 2 });
      expect(after!.properties.blob_ref).not.toBe(before!.properties.blob_ref);
      expect(value(await a.device().queue())).toEqual([]);
    },
    TIMEOUT,
  );

  const waiting: [string, (dir: string, turn: number) => void][] = [
    [
      "move",
      (dir, turn) => {
        const from = turn === 1 ? "Note.md" : `${String(turn - 1)}/Note.md`;
        mkdirSync(join(dir, String(turn)));
        renameSync(join(dir, from), join(dir, String(turn), "Note.md"));
      },
    ],
    [
      "change of form",
      (dir) => {
        const path = join(dir, "Note.md");
        const [, first, rest] =
          /^---\n(.*\n)([^]*)$/.exec(readFileSync(path, "utf8")) ?? [];
        writeFileSync(path, `---\n${rest!.replace("---\n", `${first!}---\n`)}`);
      },
    ],
  ];
  it.each(waiting)(
    "goes on where a pull writes another client's edit over a note whose %s waits to be sent",
    async (_waits, change) => {
      const w = await world("not-rolled-back-waiting-edge");
      const { a } = await followed(w, "not-rolled-back-waiting-edge");
      const id = idOf(a);
      const image = await w.original.image();
      // So the edge that places the note is at a later version than the note.
      for (const turn of [1, 2]) {
        change(a.dir, turn);
        value(await a.push());
      }
      change(a.dir, 3);
      w.answerInstead((method, path) =>
        method === "PATCH" && path.startsWith("/edges/")
          ? OUT_OF_REACH
          : undefined,
      );
      value(await a.push());
      expect(
        value(await a.device().queue()).map((row) => [row.kind, row.verdict]),
        "the witness: the write to the edge waits",
      ).toEqual([["update_edge", null]]);
      await editedElsewhere(w, id, 1);
      value(await a.pullCatchingUp());
      w.answerInstead(() => undefined);
      const [[path, text]] = Object.entries(files(a.dir)) as [[string, string]];
      expect(text).toContain("theirs 0");

      value(await a.push());
      value(await a.pullCatchingUp());
      expect(value(await a.status()).files).toEqual([
        expect.objectContaining({ path, item_id: id, status: "in_step" }),
      ]);
      expect(files(a.dir)).toEqual({ [path]: text });
      // The witness: the same folder stops once its server goes back.
      await w.restore(image);
      stopped(await a.push());
    },
    TIMEOUT,
  );
});

describe("a folder whose server holds another writer's later change", () => {
  // The server's clock moves on and its log loses events, which a second run against the same image could not undo.
  it(
    "goes on when another writer changes a note and its link after this folder sent them, and a refill runs before the folder takes its own events",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("rolled-back-other-writer");
      const made = await w.client().createFolder({
        title: "rolled-back-other-writer",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const a = mac(w, "rolled-back-other-writer").at("A");
      value(await a.add(made.data.item.id));
      const cursor = value(await a.push()).catch_up.caught_up?.cursor;
      expect(cursor).toBeDefined();
      const image = await w.original.image();
      writeFileSync(join(a.dir, "Note.md"), note("Note", "mine"));
      // Sent and answered, and its own events not yet taken.
      value(await a.pushSendOnly());
      const listed = await w.client().listItems({ type: "core.note" });
      expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
      const id = listed.data.data[0]!.id;
      const placed = await w.client().listItemEdges(id, {
        edge_type: "in-folder",
      });
      expect(placed.ok, JSON.stringify(placed.error)).toBe(true);
      const edge = placed.data.data[0]!;
      const moved = await w.client().updateEdge(edge.id, {
        properties: { path: "Moved.md" },
        version: edge.version,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      await editedElsewhere(w, id, 1);
      // So the folder refills, comparing its copy with the server, before it takes the events of its own writes.
      await ageLogPast(w, image, cursor!, signal);
      const since = w.writes.length;
      const pushed = value(await a.push());
      expect(pushed.catch_up.hydrated, "no refill ran").not.toBeNull();
      // Only the placements of the notes written while the log aged, which the pull brings in.
      expect(
        sentSince(w, since),
        "the push sent a write back over the other writer's change",
      ).toEqual(Array<string>(5).fill("POST /edges"));
      const status = value(await a.status());
      expect(status.files).toHaveLength(6);
      expect(status.files).toContainEqual(
        expect.objectContaining({ path: "Moved.md", item_id: id }),
      );
      expect(
        status.files.filter((file) => file.status !== "in_step"),
        "a write waits",
      ).toEqual([]);
      expect(files(a.dir)["Moved.md"]).toContain("theirs 0");
      // The witness: the same checks stop the folder once its server goes back to before this folder's write.
      await w.restore(image);
      stopped(await a.push());
    },
  );
});

describe("two Macs over a server rolled back", () => {
  it(
    "stops the Mac whose writes the server lost and lets the Mac that lost nothing go on, then follows the first Mac's re-add",
    async () => {
      const w = await world("rolled-back-two-macs");
      const { a, folder } = await followed(w, "rolled-back-two-macs");
      const other = mac(w, "rolled-back-two-macs-b");
      const b = other.at("B");
      const image = await w.original.image();
      value(await b.add(folder));
      value(await b.push());
      // Only A writes after the image; B's copy holds what the image holds and more.
      edit(a, "before the image", "after the image");
      value(await a.push());
      await w.restore(image);
      stopped(await a.push());
      // The witness that B goes on: its push sends its own edit.
      edit(b, "before the image", "from B after the rollback");
      value(await b.push());
      const id = idOf(b);
      expect(
        (await w.client().getItem(id)).data?.item.properties,
      ).toMatchObject({ body: "from B after the rollback\n" });
      // A is added again; its lost edit becomes a conflicted copy, which B then follows.
      value(await a.remove());
      const aside = `${a.dir}.before-restore`;
      renameSync(a.dir, aside);
      mkdirSync(a.dir);
      cpSync(aside, a.dir, {
        recursive: true,
        filter: (source) => basename(source) !== ".marfa",
      });
      const readded = mac(w, "rolled-back-two-macs-a2").at("A");
      rmSync(readded.dir, { recursive: true, force: true });
      renameSync(a.dir, readded.dir);
      value(await readded.add(folder));
      value(await readded.push());
      value(await b.push());
      const inB = Object.values(files(b.dir));
      expect(inB.some((text) => text.includes("after the image"))).toBe(true);
      expect(
        inB.some((text) => text.includes("from B after the rollback")),
      ).toBe(true);
      rmSync(aside, { recursive: true, force: true });
    },
    TIMEOUT,
  );
});

describe("a folder with nothing waiting to send whose run would still send, over a server put back", () => {
  it(
    "sends no change naming the item its query narrows beneath to a server put back, and stops",
    async () => {
      const w = await world("rolled-back-beneath");
      const made = await w.client().createFolder({
        title: "rolled-back-beneath",
        query: { types: ["core.note"], beneath: "Project.md" },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const folder = made.data.item.id;
      const a = mac(w, "rolled-back-beneath").at("A");
      writeFileSync(join(a.dir, "Project.md"), note("Project", "the project"));
      value(await a.add(folder));
      const door = `PATCH /folders/${folder}`;
      w.answerInstead((method, path) =>
        `${method} ${path}` === door
          ? {
              status: 503,
              body: {
                error: { code: "unavailable", message: "The server is busy" },
              },
            }
          : undefined,
      );
      let since = w.writes.length;
      const first = await a.push();
      w.answerInstead(() => undefined);
      expect(JSON.stringify(first)).toContain("not sent yet");
      // The witness: a push with the path waiting sends the change.
      expect(sentSince(w, since)).toContain(door);
      const image = await w.original.image();
      const other = await w.client().createItem({
        type: "core.note",
        properties: { title: "Other", body: "elsewhere\n" },
      });
      expect(other.ok, JSON.stringify(other.error)).toBe(true);
      value(await a.pullCatchingUp());
      await w.restore(image);
      const on = files(a.dir);
      since = w.writes.length;
      stopped(await a.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(a.dir)).toEqual(on);
      const held = await w.client().getItem(folder);
      expect(held.data?.item.properties.query).toMatchObject({
        beneath: "Project.md",
      });
    },
    TIMEOUT,
  );

  it(
    "sends no move of a conflicted copy's placement that a stopped push left due to a server put back, and stops",
    async () => {
      const w = await world("rolled-back-copy-placement");
      const { a, folder } = await followed(w, "rolled-back-copy-placement");
      const id = idOf(a);
      // The original placed away from the person's file, so its copy is placed away too and must be moved.
      const placed = await w.client().listItemEdges(id, {
        edge_type: "in-folder",
      });
      expect(placed.ok, JSON.stringify(placed.error)).toBe(true);
      const edge = placed.data.data[0]!;
      const moved = await w.client().updateEdge(edge.id, {
        properties: { path: "Elsewhere.md" },
        version: edge.version,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      const image = await w.original.image();
      // Directories added again holding text the item never held, each left by a stopped push with its copy's move due.
      const due = async (label: string): Promise<CliFolder> => {
        const dir = mac(w, label).at("B");
        writeFileSync(
          join(dir.dir, "Note.md"),
          `---\nmarfa_id: ${id}\nmarfa_version: 1\ntitle: Note\n---\nmine from ${label}\n`,
        );
        value(await dir.add(folder));
        const cut = await withFault("copy-placement-move-fails", () =>
          dir.push(),
        );
        expect(JSON.stringify(cut)).toContain(
          "injected failure to move a copy's placement",
        );
        return dir;
      };
      const witness = await due("rolled-back-copy-placement-witness");
      const b = await due("rolled-back-copy-placement-b");
      // The witness: on the server as it is, the next push sends the move.
      let since = w.writes.length;
      value(await witness.push());
      expect(sentSince(w, since)).toContainEqual(
        expect.stringMatching(/^PATCH \/edges\//),
      );
      await w.restore(image);
      const on = files(b.dir);
      since = w.writes.length;
      stopped(await b.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(b.dir)).toEqual(on);
    },
    TIMEOUT,
  );

  it(
    "sends no link whose name an earlier push left waiting on its lookup to a server put back, and stops",
    async () => {
      const w = await world("rolled-back-link-name");
      // Outside the folder's slice, so only the server's title lookup names it.
      const elsewhere = await w.client().createItem({
        type: "core.bookmark",
        tier: "feed",
        properties: {
          title: "Elsewhere",
          url: "https://example.com/elsewhere",
        },
      });
      expect(elsewhere.ok, JSON.stringify(elsewhere.error)).toBe(true);
      const made = await w.client().createFolder({
        title: "rolled-back-link-name",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const folder = made.data.item.id;
      const witness = mac(w, "rolled-back-link-name-witness").at("B");
      const b = mac(w, "rolled-back-link-name-b").at("B");
      value(await witness.add(folder));
      value(await b.add(folder));
      // Held busy until the restore, so each name stays waiting and no catch-up settles it.
      const busy = (): void =>
        w.answerInstead((method, path) =>
          `${method} ${path}` === "POST /items/titles"
            ? {
                status: 503,
                body: {
                  error: { code: "unavailable", message: "The server is busy" },
                },
              }
            : undefined,
        );
      busy();
      for (const [dir, name] of [
        [witness, "Witness"],
        [b, "Linked"],
      ] as const) {
        writeFileSync(
          join(dir.dir, `${name}.md`),
          note(name, "See [[Elsewhere]]."),
        );
        await dir.push();
      }
      const image = await w.original.image();
      // Outside the slice, so the catch-up takes an event and queues no placement.
      const other = await w.client().createItem({
        type: "core.bookmark",
        tier: "feed",
        properties: { title: "Other", url: "https://example.com/other" },
      });
      expect(other.ok, JSON.stringify(other.error)).toBe(true);
      value(await b.pullCatchingUp());
      w.answerInstead(() => undefined);
      // The witness: on the server as it is, the next push sends the link.
      let since = w.writes.length;
      value(await witness.push());
      expect(sentSince(w, since)).toContain("POST /edges");
      await w.restore(image);
      const on = files(b.dir);
      since = w.writes.length;
      stopped(await b.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(b.dir)).toEqual(on);
    },
    TIMEOUT,
  );

  it(
    "sends no link a stopped push left to make again after its move found the edge gone, to a server put back, and stops",
    async () => {
      const w = await world("rolled-back-gone-move");
      const made = await w.client().createFolder({
        title: "rolled-back-gone-move",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const folder = made.data.item.id;
      const a = mac(w, "rolled-back-gone-move").at("A");
      value(await a.add(folder));
      writeFileSync(join(a.dir, "First.md"), note("First", "one"));
      writeFileSync(join(a.dir, "Second.md"), note("Second", "two"));
      writeFileSync(
        join(a.dir, "Note.md"),
        `---\ntitle: Note\nin-thread: "[[First]]"\n---\nthe note\n`,
      );
      value(await a.push());
      value(await a.push());
      const id = idOf(a);
      const threads = await w.client().listItemEdges(id, {
        edge_type: "in-thread",
      });
      expect(threads.ok, JSON.stringify(threads.error)).toBe(true);
      expect(threads.data.data).toHaveLength(1);
      const witness = mac(w, "rolled-back-gone-move-witness").at("B");
      const b = mac(w, "rolled-back-gone-move-b").at("B");
      value(await witness.add(folder));
      value(await witness.push());
      value(await b.add(folder));
      value(await b.push());
      const image = await w.original.image();
      // Outside the slice, so the catch-up takes an event past the image and queues no placement.
      const other = await w.client().createItem({
        type: "core.bookmark",
        tier: "feed",
        properties: { title: "Other", url: "https://example.com/other" },
      });
      expect(other.ok, JSON.stringify(other.error)).toBe(true);
      value(await b.pullCatchingUp());
      // After the catch-up, which would take the line out of the file.
      const gone = await w.client().deleteEdge(threads.data.data[0]!.id);
      expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
      // Each directory moves the link, which the server refuses as gone, and is cut before it makes the link again.
      for (const dir of [witness, b]) {
        const path = join(dir.dir, "Note.md");
        const text = readFileSync(path, "utf8");
        expect(text).toContain("[[First]]");
        writeFileSync(path, text.replace("[[First]]", "[[Second]]"));
        const since = w.writes.length;
        const cut = await withFault("gone-edge-remake-fails", () => dir.push());
        expect(JSON.stringify(cut)).toContain(
          "injected failure to remake a link whose edge was gone",
        );
        expect(sentSince(w, since)).toContainEqual(
          expect.stringMatching(/^PATCH \/edges\//),
        );
      }
      // The witness: on the server as it is, the next push makes the link again.
      let since = w.writes.length;
      value(await witness.push());
      expect(sentSince(w, since)).toContain("POST /edges");
      await w.restore(image);
      const on = files(b.dir);
      since = w.writes.length;
      stopped(await b.push());
      expect(sentSince(w, since), "the push sent after the restore").toEqual(
        [],
      );
      expect(files(b.dir)).toEqual(on);
    },
    TIMEOUT,
  );
});
