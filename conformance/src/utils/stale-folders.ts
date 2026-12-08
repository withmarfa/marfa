import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { socketRoot } from "./socket-root.js";
import {
  isRunning,
  RUN_FOLDER_PATTERN,
  SHORT_FOLDER_PATTERN,
  unlockAndRemove,
} from "./temp-folder.js";

/** A control folder is named for no process until its supervisor starts, which a boot does within this long. */
export const BOOT_BUDGET_MS = 180_000;

export const CONTROL_FOLDER_PATTERN = /^c-[A-Za-z0-9]{6}$/;
export const OWNER_FILE = "owner";

function recordedOwner(path: string): number | undefined {
  try {
    const pid = Number(readFileSync(join(path, OWNER_FILE), "utf8").trim());
    return Number.isSafeInteger(pid) && pid > 0 ? pid : undefined;
  } catch {
    return undefined;
  }
}

function owner(name: string, path: string): number | "unrecorded" | undefined {
  const run = RUN_FOLDER_PATTERN.exec(name) ?? SHORT_FOLDER_PATTERN.exec(name);
  if (run !== null) return Number(run[1]);
  if (CONTROL_FOLDER_PATTERN.test(name))
    return recordedOwner(path) ?? "unrecorded";
  return undefined;
}

/** Removes the folders in `dir` whose recorded process is gone and returns their paths. A sweep never fails a run, so every error is dropped. */
export function sweepStaleFolders(
  dir: string,
  now: number = Date.now(),
): string[] {
  const removed: string[] = [];
  let names: string[];
  try {
    names = readdirSync(dir);
  } catch {
    return removed;
  }
  for (const name of names) {
    try {
      const path = join(dir, name);
      const stat = lstatSync(path);
      if (
        !stat.isDirectory() ||
        stat.isSymbolicLink() ||
        stat.uid !== process.getuid?.()
      ) {
        continue;
      }
      const who = owner(name, path);
      if (who === undefined) continue;
      const stale =
        who === "unrecorded"
          ? now - stat.mtimeMs > BOOT_BUDGET_MS
          : !isRunning(who);
      if (!stale) continue;
      unlockAndRemove(path);
      removed.push(path);
    } catch {}
  }
  return removed;
}

/** The leftovers of earlier runs in the socket root, which `marfa:up` and a run's setup sweep. */
export function sweepSocketRoot(): string[] {
  try {
    return process.getuid === undefined ? [] : sweepStaleFolders(socketRoot());
  } catch {
    return [];
  }
}

/** The run folders of earlier runs in the temporary folder. */
export function sweepRunFolders(): string[] {
  try {
    return sweepStaleFolders(tmpdir());
  } catch {
    return [];
  }
}
