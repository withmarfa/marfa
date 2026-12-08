import { lstatSync, mkdirSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** A socket path is limited to 103 bytes on a Mac, and an agent's own temporary folder alone can pass that, so every folder that holds a socket goes in one short, fixed place. */
const PARENT = "/tmp";

export interface SocketRootOptions {
  /** Where the per-user folder is made. */
  parent?: string;
  /** The user who must own it; `undefined` stands for a platform with no user ids. */
  uid?: number | undefined;
}

/**
 * The folder for sockets and what holds them: `/tmp/marfa-<uid>`, resolved through any link in its parent, made closed to everyone but its owner.
 *
 * It refuses a folder that is not a directory, is a symbolic link, belongs to someone else or is open to group or others, and never changes a folder it did not make. With no user ids it is the temporary folder.
 */
export function socketRoot(options: SocketRootOptions = {}): string {
  const uid = "uid" in options ? options.uid : process.getuid?.();
  if (uid === undefined) return realpathSync(tmpdir());
  const path = join(realpathSync(options.parent ?? PARENT), `marfa-${uid}`);
  try {
    mkdirSync(path, { mode: 0o700 });
  } catch (error) {
    // Another process made it first: it is checked like any folder already there.
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
  }
  const stat = lstatSync(path);
  if (
    !stat.isDirectory() ||
    stat.isSymbolicLink() ||
    stat.uid !== uid ||
    (stat.mode & 0o077) !== 0
  ) {
    throw new Error(
      `${path} must be a directory owned by user ${String(uid)} and closed to group and others (mode 0700), not a link; remove it or fix it, and run again`,
    );
  }
  return realpathSync(path);
}
