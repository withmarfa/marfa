import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { socketRoot } from "./socket-root.js";
import {
  detachImages,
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

type Where = "run folders" | "socket root";

function signalled(target: number): boolean {
  try {
    process.kill(target, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** The process that decides whether a folder is live, or "unrecorded" for a control folder still being made. */
function owner(
  where: Where,
  name: string,
  path: string,
): { pid: number; group: boolean } | "unrecorded" | undefined {
  if (where === "run folders") {
    const run = RUN_FOLDER_PATTERN.exec(name);
    return run === null ? undefined : { pid: Number(run[1]), group: false };
  }
  const short = SHORT_FOLDER_PATTERN.exec(name);
  if (short !== null) return { pid: Number(short[1]), group: false };
  if (!CONTROL_FOLDER_PATTERN.test(name)) return undefined;
  const recorded = recordedOwner(path);
  // The recorded supervisor leads a process group, and the server outlives it if only it dies.
  return recorded === undefined ? "unrecorded" : { pid: recorded, group: true };
}

/** Removes the folders in `dir` whose recorded process is gone and returns their paths. A sweep never fails a run, so every error is dropped. */
export function sweepStaleFolders(
  dir: string,
  where: Where,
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
      const who = owner(where, name, path);
      if (who === undefined) continue;
      const stale =
        who === "unrecorded"
          ? now - stat.mtimeMs > BOOT_BUDGET_MS
          : !signalled(who.group ? -who.pid : who.pid);
      if (!stale) continue;
      unlockAndRemove(path);
      removed.push(path);
    } catch {}
  }
  return removed;
}

/** Detaches the images whose file is in the run folder of an ended run. It goes by the path `hdiutil` holds, so it also finds one whose folder has since been removed. */
export function sweepStaleImages(): void {
  try {
    detachImages((path) =>
      path.split(sep).some((name) => {
        const run = RUN_FOLDER_PATTERN.exec(name);
        return run !== null && !signalled(Number(run[1]));
      }),
    );
  } catch {}
}

/** The leftovers of earlier runs in the socket root, which `marfa:up` and a run's setup sweep. */
export function sweepSocketRoot(): string[] {
  try {
    return process.getuid === undefined
      ? []
      : sweepStaleFolders(socketRoot(), "socket root");
  } catch {
    return [];
  }
}

/** The run folders of earlier runs in the temporary folder. */
export function sweepRunFolders(): string[] {
  try {
    return sweepStaleFolders(tmpdir(), "run folders");
  } catch {
    return [];
  }
}
