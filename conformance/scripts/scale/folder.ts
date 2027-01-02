import {
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, resolve } from "node:path";
import { scalar } from "../../src/utils/scale/figures.js";
import {
  FIRST_SYNC_COVERS,
  firstSyncMs,
  requestsIn,
  waitsIn,
} from "../../src/utils/scale/folder-figures.js";
import {
  folderAttachment,
  folderNote,
} from "../../src/utils/scale/folder-generator.js";
import { judgeExactCount } from "../../src/utils/scale/judging.js";
import { api, log, ok, Recorder, stateDir } from "./context.js";
import { cliEnv, runBounded, type Ran } from "./processes.js";

export const DEFAULT_NOTES = 10_000;
/** An attachment's bytes take a request of their own, so the count of requests shows at once when the rest of its writes stop sharing theirs. More would leave the first sync no room under its ceiling. */
const NOTES_PER_ATTACHMENT = 100;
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

export function failureOf(ran: Ran, what: string): string {
  return ran.timedOut
    ? `${what} did not finish in time`
    : `${what} exited with ${ran.exit}: ${ran.stderr.slice(-300)}`;
}

function writeFiles(
  dir: string,
  notes: number,
  attachments: number,
  attempt: number,
): void {
  rmSync(dir, { recursive: true, force: true });
  const write = (path: string, content: string | Buffer) => {
    const file = resolve(dir, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, content);
  };
  for (let n = 1; n <= notes; n++) {
    const { path, text } = folderNote(n, attempt);
    write(path, text);
  }
  for (let n = 1; n <= attachments; n++) {
    const { path, bytes } = folderAttachment(n, attempt);
    write(path, bytes);
  }
}

/** Every other step measures without the limiter, so this one leaves it off. */
async function rateLimiter(on: boolean): Promise<void> {
  const changed = await api("PATCH", "/config", { rate_limit_enabled: on });
  if (!ok(changed)) {
    throw new Error(
      `turning the rate limiter ${on ? "on" : "off"} answered ${changed.status}: ${changed.text.slice(0, 300)}`,
    );
  }
}

const serverLog = () => resolve(stateDir(), "server.log");

export async function folderKey(
  label: string,
  source: string,
): Promise<string> {
  const minted = await api("POST", "/keys", { label, source });
  if (!ok(minted)) {
    throw new Error(
      `the folder's key was refused with ${minted.status}: ${minted.text.slice(0, 300)}`,
    );
  }
  return (minted.json() as { key: string }).key;
}

export async function createFolder(
  registry: string,
  settings: object,
): Promise<string> {
  const created = await runBounded(
    ["--json", "folders", "create", "--body", JSON.stringify(settings)],
    cliEnv({ registry }),
    60_000,
  );
  if (created.exit !== 0) throw new Error(failureOf(created, "folders create"));
  return (JSON.parse(created.stdout) as { item: { id: string } }).item.id;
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
  const attachments = Math.ceil(notes / NOTES_PER_ATTACHMENT);
  writeFiles(dir, notes, attachments, attempt);
  log(
    `wrote ${notes.toLocaleString()} notes and ${attachments.toLocaleString()} attachments`,
  );

  const key = await folderKey("scale-folder", source);
  const folderId = await createFolder(registry, {
    title: "Scale folder",
    query: {
      types: ["core.note", "core.file"],
      filter: `source eq "${source}"`,
    },
    defaults: { type: "core.note" },
  });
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

  await rateLimiter(true);
  try {
    await firstSync(recorder, bench, attachments, env);
  } finally {
    await rateLimiter(false);
  }
}

async function firstSync(
  recorder: Recorder,
  { dir, folderId, notes, source }: FolderBench,
  attachments: number,
  env: NodeJS.ProcessEnv,
): Promise<void> {
  const logged = statSync(serverLog()).size;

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
    failed = failureOf(added, "folders add");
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
  if (hydrate.exit !== 0) failed = failureOf(hydrate, "the hydration");
  recorder.add(
    scalar("folder_hydrate", "s", hydrate.ms / 1000, {
      errors: hydrate.exit === 0 ? 0 : 1,
      ...(hydrate.exit === 0 ? {} : { note: failed ?? "" }),
    }),
  );

  let scan: Ran | null = null;
  if (failed === null) {
    scan = await runBounded(["--json", "folders", "scan", dir], env, left());
    if (scan.exit !== 0) failed = failureOf(scan, "the scan");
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
    if (push.exit !== 0) failed = failureOf(push, "the push");
    recorder.add(
      scalar("folder_push", "s", push.ms / 1000, {
        errors: push.exit === 0 ? 0 : 1,
        ...(push.exit === 0 ? {} : { note: failed ?? "" }),
      }),
    );
  }

  const endedAt = performance.now();
  const requests = requestsIn(readFileSync(serverLog()).subarray(logged));
  recorder.add(
    scalar("folder_first_sync_requests", "count", requests, {
      note: `${attachments} attachments and ${notes} notes, with the rate limiter on; the push waited ${waitsIn(push?.stderr ?? "")} time(s)`,
    }),
  );

  // Counted on the server, not taken from the commands' own reports.
  const counted = async (type: string, wanted: number, what: string) => {
    const stats = await api(
      "GET",
      `/items/stats?source=${encodeURIComponent(source)}&type=${type}`,
    );
    return judgeExactCount(stats.status, stats.text, wanted, what);
  };
  const held = await counted("core.note", notes, "note");
  recorder.add(
    scalar("folder_notes_synced", "count", held.value, {
      errors: held.errors,
      ...(held.note === null ? {} : { note: held.note }),
    }),
  );
  const files = await counted("core.file", attachments, "attachment");
  recorder.add(
    scalar("folder_attachments_synced", "count", files.value, {
      errors: files.errors,
      ...(files.note === null ? {} : { note: files.note }),
    }),
  );

  const problem = failed ?? held.note ?? files.note;
  recorder.add(
    scalar("folder_first_sync", "s", firstSyncMs(started, endedAt) / 1000, {
      errors:
        failed === null && held.errors === 0 && files.errors === 0 ? 0 : 1,
      note:
        problem === null
          ? FIRST_SYNC_COVERS
          : `${FIRST_SYNC_COVERS}; ${problem}`,
    }),
  );
  recorder.finish();
}
