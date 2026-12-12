import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { scalar } from "../../src/utils/scale/figures.js";
import {
  FIRST_SYNC_COVERS,
  firstSyncMs,
} from "../../src/utils/scale/folder-figures.js";
import { folderNote } from "../../src/utils/scale/folder-generator.js";
import { judgeExactCount } from "../../src/utils/scale/judging.js";
import { api, log, ok, Recorder, stateDir } from "./context.js";
import { cliEnv, runBounded, type Ran } from "./processes.js";

export const DEFAULT_NOTES = 10_000;
const FIRST_SYNC_LIMIT_MS = 20 * 60_000;
const FOLDER_SOURCE = "scale-folder";

/** A rerun gets a source of its own, so the notes it counts are its own. The first run's notes stay on the server, so a rerun's titles carry its attempt (`folderNoteTitle`) and its links stay among its own notes. */
function sourceOf(attempt: number): string {
  return attempt === 0 ? FOLDER_SOURCE : `${FOLDER_SOURCE}-${attempt}`;
}

export function targetNotes(): number {
  const raw = process.env.MARFA_SCALE_NOTES;
  if (raw === undefined || raw.trim() === "") return DEFAULT_NOTES;
  const notes = Number(raw);
  if (!Number.isSafeInteger(notes) || notes < 100) {
    throw new Error(
      `MARFA_SCALE_NOTES is ${raw}; it needs a whole number of at least 100`,
    );
  }
  return notes;
}

export interface FolderBench {
  folderId: string;
  source: string;
  attempt: number;
  key: string;
  dir: string;
  registry: string;
  notes: number;
}

export function benchFile(): string {
  return resolve(stateDir(), "folder-bench.json");
}

export function readBench(): FolderBench {
  try {
    return JSON.parse(readFileSync(benchFile(), "utf8")) as FolderBench;
  } catch {
    throw new Error("the folder step left no folder; it did not finish");
  }
}

function note(ran: Ran, what: string): string {
  return ran.timedOut
    ? `${what} did not finish in time`
    : `${what} exited with ${ran.exit}: ${ran.stderr.slice(-300)}`;
}

function writeNotes(dir: string, notes: number, attempt: number): void {
  rmSync(dir, { recursive: true, force: true });
  for (let n = 1; n <= notes; n++) {
    const { path, text } = folderNote(n, attempt);
    const file = resolve(dir, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
}

export async function folder(attempt = 0): Promise<void> {
  const source = sourceOf(attempt);
  const recorder = new Recorder("folder");
  const notes = targetNotes();
  const root = resolve(stateDir(), "folder-bench");
  const dir = resolve(root, "notes");
  const registry = resolve(root, "folders.json");
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  writeNotes(dir, notes, attempt);
  log(`wrote ${notes.toLocaleString()} notes`);

  const minted = await api("POST", "/keys", {
    label: "scale-folder",
    source,
  });
  if (!ok(minted)) {
    throw new Error(
      `the folder's key was refused with ${minted.status}: ${minted.text.slice(0, 300)}`,
    );
  }
  const key = (minted.json() as { key: string }).key;
  const ownerEnv = cliEnv({ registry });
  const created = await runBounded(
    [
      "--json",
      "folders",
      "create",
      "--body",
      JSON.stringify({
        title: "Scale folder",
        query: {
          types: ["core.note"],
          filter: `source eq "${source}"`,
        },
        defaults: { type: "core.note" },
      }),
    ],
    ownerEnv,
    60_000,
  );
  if (created.exit !== 0) throw new Error(note(created, "folders create"));
  const folderId = (JSON.parse(created.stdout) as { item: { id: string } }).item
    .id;
  const env = cliEnv({ key, registry });
  const bench: FolderBench = {
    folderId,
    source,
    attempt,
    key,
    dir,
    registry,
    notes,
  };
  writeFileSync(benchFile(), JSON.stringify(bench));

  // The clock starts before `folders add`, so the figure is what a person waits from naming the folder to having it pushed.
  const started = performance.now();
  const left = () =>
    Math.max(1_000, FIRST_SYNC_LIMIT_MS - (performance.now() - started));
  let failed: string | null = null;

  const added = await runBounded(
    ["--json", "folders", "add", dir, "--folder", folderId, "--yes"],
    env,
    left(),
  );
  if (added.exit !== 0) {
    failed = note(added, "folders add");
    recorder.add(
      scalar("folder_first_sync", "s", (performance.now() - started) / 1000, {
        errors: 1,
        note: failed,
      }),
    );
    recorder.finish();
    throw new Error(failed);
  }

  const hydrate = await runBounded(["folders", "hydrate", dir], env, left());
  if (hydrate.exit !== 0) failed = note(hydrate, "the hydration");
  recorder.add(
    scalar("folder_hydrate", "s", hydrate.ms / 1000, {
      errors: hydrate.exit === 0 ? 0 : 1,
      ...(hydrate.exit === 0 ? {} : { note: failed ?? "" }),
    }),
  );

  let scan: Ran | null = null;
  if (failed === null) {
    scan = await runBounded(["--json", "folders", "scan", dir], env, left());
    if (scan.exit !== 0) failed = note(scan, "the scan");
    recorder.add(
      scalar("folder_scan", "s", scan.ms / 1000, {
        errors: scan.exit === 0 ? 0 : 1,
        ...(scan.exit === 0 ? {} : { note: failed ?? "" }),
      }),
    );
  }

  let push: Ran | null = null;
  if (failed === null) {
    push = await runBounded(["folders", "push", dir], env, left());
    if (push.exit !== 0) failed = note(push, "the push");
    recorder.add(
      scalar("folder_push", "s", push.ms / 1000, {
        errors: push.exit === 0 ? 0 : 1,
        ...(push.exit === 0 ? {} : { note: failed ?? "" }),
      }),
    );
  }

  const endedAt = performance.now();

  // Counted on the server, not taken from the commands' own reports.
  const stats = await api(
    "GET",
    `/items/stats?source=${encodeURIComponent(source)}&type=core.note`,
  );
  const held = judgeExactCount(stats.status, stats.text, notes, "note");
  recorder.add(
    scalar("folder_notes_synced", "count", held.value, {
      errors: held.errors,
      ...(held.note === null ? {} : { note: held.note }),
    }),
  );

  const problem = failed ?? held.note;
  recorder.add(
    scalar("folder_first_sync", "s", firstSyncMs(started, endedAt) / 1000, {
      errors: failed === null && held.errors === 0 ? 0 : 1,
      note:
        problem === null
          ? FIRST_SYNC_COVERS
          : `${FIRST_SYNC_COVERS}; ${problem}`,
    }),
  );
  recorder.finish();
}
