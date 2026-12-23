import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { ownerKey } from "../../utils/plugin-connector.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { Cli, once, releaseHeld, requireBinary, unique } from "./harness.js";

// Each attachment's bytes go in a request of their own, so a first sync of this many meets the limit several times however its other writes are paged.
const ATTACHMENTS = 70;
const NOTES = 20;
const LIMIT = 60;
// Long enough that a slow machine still sends more than the limit inside one window.
const WINDOW_SECONDS = 5;

const WAITING = /^the server is limiting requests; waiting (\d+)s$/gm;

let server: FreshServer;
const root = tempFolder("marfa-folder-limit-");

/** Through the control socket, which no credential's window counts. */
async function configure(settings: Record<string, unknown>): Promise<void> {
  const changed = await controlRequest(server.controlSocket, "/config", {
    method: "PATCH",
    body: settings,
  });
  expect(changed.status, JSON.stringify(changed.body)).toBe(200);
}

const limited = (requests = LIMIT, seconds = WINDOW_SECONDS) =>
  configure({
    rate_limit_enabled: true,
    rate_limit_requests: requests,
    rate_limit_window_seconds: seconds,
  });

const unlimited = () => configure({ rate_limit_enabled: false });

beforeAll(async () => {
  server = await bootFreshServer("cli-folder-rate-limit", {
    MARFA_RATE_LIMIT_ENABLED: "false",
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  releaseHeld();
  await server?.stop();
  rmSync(root, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

/** A key of its own, since the server counts requests by credential and a window outlives the test that spent it. Its source keeps a test's files in its own folder. */
async function keyed(source: string): Promise<Cli> {
  const { key } = await ownerKey(server, [], { source });
  return new Cli(requireBinary(), server.apiUrl, key);
}

/** A directory with a registry of its own, as on another machine. */
interface Place {
  dir: string;
  registry: string;
  cli: Cli;
}

function place(cli: Cli, name: string): Place {
  const dir = join(root, name, "files");
  mkdirSync(dir, { recursive: true });
  const registry = join(root, name, "folders.json");
  return {
    dir,
    registry,
    cli: cli.withEnv({ MARFA_FOLDER_REGISTRY: registry }),
  };
}

async function follow(cli: Cli, folder: string, name: string): Promise<Place> {
  const here = place(cli, name);
  await here.cli.json([
    "folders",
    "add",
    here.dir,
    "--folder",
    folder,
    "--yes",
  ]);
  return here;
}

async function folderOf(
  cli: Cli,
  source: string,
  settings: Record<string, unknown> = {},
): Promise<string> {
  const { item } = await cli.json<{ item: { id: string } }>([
    "folders",
    "create",
    "--body",
    JSON.stringify({
      title: source,
      query: {
        types: ["core.note", "core.file"],
        filter: `source eq "${source}"`,
      },
      defaults: { type: "core.note" },
      ...settings,
    }),
  ]);
  return item.id;
}

async function placed(
  name: string,
  settings: Record<string, unknown> = {},
): Promise<{ name: string; place: Place }> {
  await unlimited();
  const source = unique(name);
  const cli = await keyed(source);
  const folder = await folderOf(cli, source, settings);
  const place = await follow(cli, folder, source);
  return { name: source, place };
}

function fill(
  dir: string,
  name: string,
  { attachments = ATTACHMENTS, notes = NOTES } = {},
): void {
  mkdirSync(join(dir, "Attachments"), { recursive: true });
  for (let at = 0; at < attachments; at += 1) {
    writeFileSync(
      join(dir, "Attachments", `${name}-${String(at)}.bin`),
      `${name} bytes ${String(at)}\n`.repeat(20),
    );
  }
  for (let at = 0; at < notes; at += 1) {
    writeFileSync(
      join(dir, `${name} note ${String(at)}.md`),
      `---\ntitle: ${name} note ${String(at)}\n---\nBody ${String(at)}.\n`,
    );
  }
}

/** Each file's path and the hash of its bytes, for the files that are not documents. */
function attachmentsIn(dir: string): Map<string, string> {
  return new Map(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter(
        (path) =>
          !path.startsWith(".marfa") && statSync(join(dir, path)).isFile(),
      )
      .filter((path) => path.endsWith(".bin"))
      .map((path) => [
        path,
        createHash("sha256")
          .update(readFileSync(join(dir, path)))
          .digest("hex"),
      ]),
  );
}

const notesIn = (dir: string) =>
  readdirSync(dir).filter((name) => name.endsWith(".md")).length;

interface Pushed {
  scan: { created: number; unchanged: number; waiting: number };
  drain: {
    answered: number;
    undelivered: number;
    retry_after_seconds: number | null;
    unavailable: string | null;
  };
  pull: { written: number; absent: number; limited?: unknown };
}

const waits = (stderr: string) =>
  [...stderr.matchAll(WAITING)].map((said) => Number(said[1]));

interface Held {
  child: ChildProcess;
  said: () => { stdout: string; stderr: string };
}

function hold(place: Place, args: string[]): Held {
  const child = place.cli.hold(args);
  const said = { stdout: "", stderr: "" };
  child.stdout!.on("data", (chunk: Buffer) => {
    said.stdout += chunk.toString();
  });
  child.stderr!.on("data", (chunk: Buffer) => {
    said.stderr += chunk.toString();
  });
  return { child, said: () => said };
}

const isWaiting = (held: Held, signal: AbortSignal) =>
  pollUntil(
    () => `the push to wait: ${held.said().stderr}`,
    () => {
      if (waits(held.said().stderr).length > 0) return true;
      expect(held.child.exitCode, held.said().stderr).toBeNull();
      return undefined;
    },
    signal,
    20,
  );

describe("a folder command the server limits", () => {
  it(
    "waits and carries on until one push of notes and attachments has sent every file",
    async () => {
      const { name, place } = await placed("push");
      fill(place.dir, name);
      await limited();

      const pushed = await place.cli.run([
        "--json",
        "folders",
        "push",
        place.dir,
      ]);

      expect(pushed.code, pushed.stderr).toBe(0);
      expect(waits(pushed.stderr).length, pushed.stderr).toBeGreaterThan(0);
      for (const seconds of waits(pushed.stderr)) {
        expect(seconds).toBeLessThanOrEqual(WINDOW_SECONDS);
      }
      const report = JSON.parse(pushed.stdout) as Pushed;
      expect(report.scan).toMatchObject({
        created: ATTACHMENTS + NOTES,
        unchanged: 0,
        waiting: 0,
      });
      expect(report.drain).toMatchObject({
        undelivered: 0,
        unavailable: null,
        retry_after_seconds: null,
      });
      expect(report.pull.limited).toBeUndefined();

      await unlimited();
      const status = await place.cli.json<{ files: { status: string }[] }>([
        "folders",
        "status",
        place.dir,
      ]);
      expect(status.files).toHaveLength(ATTACHMENTS + NOTES);
      expect(new Set(status.files.map((file) => file.status))).toEqual(
        new Set(["in_step"]),
      );
      const again = await place.cli.json<Pushed>([
        "folders",
        "push",
        place.dir,
      ]);
      expect(again.scan).toMatchObject({
        created: 0,
        unchanged: ATTACHMENTS + NOTES,
      });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "brings every file to a second directory in its first push or pull",
    async () => {
      await unlimited();
      const name = unique("second");
      const cli = await keyed(name);
      const folder = await folderOf(cli, name);
      const first = await follow(cli, folder, `${name}-first`);
      fill(first.dir, name);
      await first.cli.json(["folders", "push", first.dir]);
      const sent = attachmentsIn(first.dir);
      expect(sent.size).toBe(ATTACHMENTS);

      for (const command of ["push", "pull"]) {
        await unlimited();
        const second = await follow(cli, folder, `${name}-${command}`);
        if (command === "pull") {
          // Enough for the reads a hydration starts with, and too few for all its pages.
          await limited(16, 4);
          const hydrated = await second.cli.run([
            "folders",
            "hydrate",
            second.dir,
          ]);
          expect(hydrated.code, hydrated.stderr).toBe(0);
          expect(waits(hydrated.stderr).length).toBeGreaterThan(0);
        }
        await limited();

        const brought = await second.cli.run([
          "--json",
          "folders",
          command,
          second.dir,
        ]);

        expect(brought.code, brought.stderr).toBe(0);
        expect(waits(brought.stderr).length, command).toBeGreaterThan(0);
        const report = JSON.parse(brought.stdout) as Pushed & Pushed["pull"];
        const pull = command === "push" ? report.pull : report;
        expect(pull).toMatchObject({ absent: 0 });
        expect(pull.written).toBe(ATTACHMENTS + NOTES);
        expect(attachmentsIn(second.dir)).toEqual(sent);
        expect(notesIn(second.dir)).toBe(NOTES);
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "reads the whole folder for the plan that adding a second directory shows, waiting for the rest",
    async () => {
      await unlimited();
      const name = unique("add");
      const cli = await keyed(name);
      const folder = await folderOf(cli, name);
      const first = await follow(cli, folder, `${name}-first`);
      fill(first.dir, name);
      await first.cli.json(["folders", "push", first.dir]);
      const second = place(cli, `${name}-second`);
      writeFileSync(join(second.dir, "Mine.md"), "---\ntitle: Mine\n---\nx\n");
      // Enough for the reads an add starts with, and too few for all its pages.
      await limited(16, 4);

      const added = await second.cli.run([
        "--json",
        "folders",
        "add",
        second.dir,
        "--folder",
        folder,
      ]);

      expect(added.code, added.stderr).toBe(0);
      expect(waits(added.stderr).length, added.stderr).toBeGreaterThan(0);
      expect(JSON.parse(added.stdout)).toMatchObject({
        first_sync: {
          waiting: true,
          write: ATTACHMENTS + NOTES,
          send: 1,
          unread: null,
        },
      });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "writes back every held file a person keeps, waiting for their bytes",
    async () => {
      const { name, place } = await placed("held", {
        // So that so many missing files are held one by one, not as one large removal.
        removal_threshold: { files: 1_000, fraction: 1 },
      });
      fill(place.dir, name, { notes: 0 });
      await place.cli.json(["folders", "push", place.dir]);
      const sent = attachmentsIn(place.dir);
      // An unreadable list of folders holds each missing file rather than send its delete.
      const registry = readFileSync(place.registry);
      writeFileSync(place.registry, "");
      for (const path of sent.keys()) rmSync(join(place.dir, path));
      await place.cli.run(["folders", "push", place.dir]);
      await pastTheGrace();
      await place.cli.run(["folders", "push", place.dir]);
      writeFileSync(place.registry, registry);
      const { held } = await place.cli.json<{ held: unknown[] }>([
        "folders",
        "held",
        place.dir,
      ]);
      expect(held).toHaveLength(ATTACHMENTS);
      rmSync(join(place.dir, ".marfa", "core.sqlite.blobs"), {
        recursive: true,
        force: true,
      });
      await limited();

      const kept = await place.cli.run([
        "--json",
        "folders",
        "held",
        place.dir,
        "--keep",
        ...sent.keys(),
        "--write-back",
      ]);

      expect(kept.code, kept.stderr).toBe(0);
      expect(waits(kept.stderr).length, kept.stderr).toBeGreaterThan(0);
      const report = JSON.parse(kept.stdout) as {
        written_back: string[];
        not_written_back: unknown[];
      };
      expect(report.not_written_back).toEqual([]);
      expect(report.written_back.sort()).toEqual([...sent.keys()].sort());
      expect(attachmentsIn(place.dir)).toEqual(sent);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "writes back every file a canceled removal took, waiting for their bytes",
    async () => {
      const { name, place } = await placed("restore");
      fill(place.dir, name, { notes: 0 });
      await place.cli.json(["folders", "push", place.dir]);
      const sent = attachmentsIn(place.dir);
      for (const path of sent.keys()) rmSync(join(place.dir, path));
      const held = await place.cli.json<{ scan: { paused: number } }>([
        "folders",
        "push",
        place.dir,
      ]);
      expect(held.scan.paused).toBe(ATTACHMENTS);
      // The bytes the uploads kept, so that the restore asks the server for each.
      rmSync(join(place.dir, ".marfa", "core.sqlite.blobs"), {
        recursive: true,
        force: true,
      });
      await limited();

      const restored = await place.cli.run([
        "--json",
        "folders",
        "restore",
        place.dir,
      ]);

      expect(restored.code, restored.stderr).toBe(0);
      expect(waits(restored.stderr).length).toBeGreaterThan(0);
      expect(JSON.parse(restored.stdout)).toMatchObject({
        put_back: ATTACHMENTS,
        not_written_back: [],
      });
      expect(attachmentsIn(place.dir)).toEqual(sent);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "lets the folder go while it waits, so a pause takes it and ends the push",
    async ({ signal }) => {
      const { name, place } = await placed("pause");
      fill(place.dir, name, { notes: 0 });
      await limited();
      const push = hold(place, ["folders", "push", place.dir]);
      await isWaiting(push, signal);

      const started = performance.now();
      const paused = await place.cli.json<{ paused: boolean }>([
        "folders",
        "pause",
        place.dir,
      ]);
      const took = performance.now() - started;

      expect(paused.paused).toBe(true);
      expect(took, "the pause waited for the push").toBeLessThan(5_000);
      expect(push.child.exitCode, "the push had ended already").toBeNull();
      expect(await once(push.child, "close")).toBe(1);
      const said = push.said();
      expect(said.stderr).toContain("sync_paused");
      // What the push did before the pause is still told.
      const report = JSON.parse(said.stdout) as Pushed;
      expect(report.scan.created).toBe(ATTACHMENTS);
      expect(report.drain.undelivered).toBeGreaterThan(0);

      await unlimited();
      await place.cli.json(["folders", "resume", place.dir]);
      const next = await place.cli.json<Pushed>(["folders", "push", place.dir]);
      expect(next.drain.undelivered).toBe(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "ends at Ctrl-C while it waits, and leaves the rest for the next push",
    async ({ signal }) => {
      const { name, place } = await placed("interrupt");
      fill(place.dir, name, { notes: 0 });
      await limited(LIMIT, 60);
      const push = hold(place, ["folders", "push", "--send-only", place.dir]);
      await isWaiting(push, signal);

      const interrupted = performance.now();
      push.child.kill("SIGINT");
      await once(push.child, "close");

      expect(performance.now() - interrupted).toBeLessThan(5_000);
      await unlimited();
      const next = await place.cli.json<Pushed>(["folders", "push", place.dir]);
      expect(next.drain.undelivered).toBe(0);
      expect(next.scan.waiting).toBeGreaterThan(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "gives up after three turns in a row that get nothing through, and says what is left",
    async () => {
      const { name, place } = await placed("give-up");
      await place.cli.json(["folders", "hydrate", place.dir]);
      fill(place.dir, name, { attachments: 3, notes: 2 });
      // Each window's one request asks the server who it is, which gets nothing through.
      await limited(1, 2);

      const pushed = await place.cli.run([
        "--json",
        "folders",
        "push",
        place.dir,
      ]);

      expect(pushed.code, pushed.stderr).toBe(3);
      expect(waits(pushed.stderr)).toHaveLength(2);
      expect(pushed.stderr).toMatch(
        /gave up, since the server is still limiting requests and nothing got through in 3 turns in a row; it asks for another \d+s/,
      );
      const report = JSON.parse(pushed.stdout) as Pushed;
      expect(report.scan.created).toBe(5);
      expect(report.drain.answered).toBe(0);
      expect(report.drain.undelivered).toBeGreaterThan(0);
      expect(report.drain.retry_after_seconds).toBeGreaterThan(0);

      await unlimited();
      const next = await place.cli.json<Pushed>(["folders", "push", place.dir]);
      expect(next.scan).toMatchObject({ created: 0, waiting: 5 });
      expect(next.drain.undelivered).toBe(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
