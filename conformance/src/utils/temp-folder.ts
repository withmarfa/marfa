import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  lstatSync,
  mkdtempSync,
  realpathSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { socketRoot } from "./socket-root.js";

export const RUN_LIST_VARIABLE = "MARFA_TEST_RUN_LIST";

interface TempFolders {
  folder: string | undefined;
  elsewhere: string[];
  actions: (() => void)[];
  handlersInstalled: boolean;
  runList: { path: string; setups: number } | undefined;
}

const KEY = Symbol.for("marfa.conformance.temp-folders");

// One state per process, not per module: Vitest evaluates a module again for
// every file, and every evaluation would otherwise add its own handlers.
const state = ((globalThis as Record<symbol, unknown>)[KEY] ??= {
  folder: undefined,
  elsewhere: [],
  actions: [],
  handlersInstalled: false,
  runList: undefined,
} satisfies TempFolders) as TempFolders;

/** A run folder's name holds the process that made it, which is how a later run knows it was left. */
export const RUN_FOLDER_PATTERN = /^marfa-r-(\d+)-[A-Za-z0-9]{6}$/;
/** A short folder's name holds its maker's process the same way. */
export const SHORT_FOLDER_PATTERN = /^t-(\d+)-/;

/** `short: true` makes the folder in the socket root, for one that holds a socket: the environment's temporary folder can be too long for a socket path. */
export function tempFolder(
  prefix: string,
  options: { short?: boolean; parent?: string } = {},
): string {
  install();
  if (options.parent !== undefined) {
    const made = realpathSync(mkdtempSync(join(options.parent, prefix)));
    state.elsewhere.push(made);
    return made;
  }
  if (options.short === true) {
    const made = realpathSync(
      mkdtempSync(join(socketRoot(), `t-${String(process.pid)}-${prefix}`)),
    );
    state.elsewhere.push(made);
    listFolder(made);
    return made;
  }
  return realpathSync(mkdtempSync(join(runFolder(), prefix)));
}

function listFolder(path: string): void {
  const list = process.env[RUN_LIST_VARIABLE];
  if (list !== undefined && existsSync(list)) appendFileSync(list, `${path}\n`);
}

function runFolder(): string {
  if (state.folder !== undefined) return state.folder;
  const made = realpathSync(
    mkdtempSync(
      join(realpathSync(tmpdir()), `marfa-r-${String(process.pid)}-`),
    ),
  );
  state.folder = made;
  listFolder(made);
  return made;
}

/** Vitest runs a project's setup once per project in one process, so every project shares the list and only the last to tear down may check it. */
export function joinRunList(make: () => string): string {
  if (state.runList === undefined) {
    const path = make();
    state.runList = { path, setups: 0 };
    process.env[RUN_LIST_VARIABLE] = path;
  }
  state.runList.setups += 1;
  return state.runList.path;
}

export function leaveRunList(): string | undefined {
  const list = state.runList;
  if (list === undefined) return undefined;
  list.setups -= 1;
  if (list.setups > 0) return undefined;
  state.runList = undefined;
  delete process.env[RUN_LIST_VARIABLE];
  return list.path;
}

/** Actions run last in, first out, before any folder is removed, and one that throws does not stop the rest. */
export function onCleanup(action: () => void): void {
  install();
  state.actions.push(action);
}

/** Refuses a path this process did not make, so a wrong path cannot take anything else with it. */
export function removeTempFolder(path: string): void {
  if (!existsSync(path)) return;
  const real = realpathSync(path);
  const mine =
    (state.folder !== undefined && real.startsWith(state.folder + sep)) ||
    state.elsewhere.includes(real);
  if (!mine) throw new Error(`${path} was not made by tempFolder`);
  unlockAndRemove(real);
}

export function removeTempFolders(): void {
  const failures: unknown[] = [];
  for (const action of state.actions.splice(0).reverse()) {
    try {
      action();
    } catch (error) {
      failures.push(error);
    }
  }
  const folders = [
    ...(state.folder === undefined ? [] : [state.folder]),
    ...state.elsewhere.splice(0),
  ];
  state.folder = undefined;
  for (const folder of folders) {
    try {
      unlockAndRemove(folder);
    } catch (error) {
      failures.push(error);
    }
  }
  if (failures.length === 1) throw failures[0];
  if (failures.length > 1) {
    throw new AggregateError(failures, "the run's cleanup did not finish");
  }
}

export function unlockAndRemove(path: string): void {
  if (lstatSync(path, { throwIfNoEntry: false }) === undefined) return;
  if (process.platform === "darwin") {
    spawnSync("chflags", ["-R", "nouchg", path]);
    spawnSync("chmod", ["-R", "-N", path]);
  }
  spawnSync("chmod", ["-R", "u+rwx", path]);
  rmSync(path, { recursive: true, force: true });
}

interface AttachedImage {
  path: string;
  device: string;
  mounts: string[];
}

function attachedImages(): AttachedImage[] {
  const listed = spawnSync("hdiutil", ["info"], {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (listed.error !== undefined || listed.status !== 0) {
    throw new Error(
      `could not list the attached disk images: ${listed.error ?? String(listed.stderr)}`,
    );
  }
  const images: AttachedImage[] = [];
  for (const block of listed.stdout.split(/^=+$/m)) {
    const path = /^image-path\s*:\s*(.+)$/m.exec(block)?.[1];
    const device = /^(\/dev\/disk\d+)\t/m.exec(block)?.[1];
    if (path === undefined || device === undefined) continue;
    const mounts = block
      .split("\n")
      .filter((line) => line.startsWith("/dev/"))
      .map((line) => line.split("\t")[2])
      .filter((mount): mount is string => mount !== undefined && mount !== "");
    images.push({ path, device, mounts });
  }
  return images;
}

// Unmounting a volume leaves its image attached, so this checks the image, not the mount point.
function detachImageFile(path: string): void {
  const pause = new Int32Array(new SharedArrayBuffer(4));
  const end = Date.now() + 15_000;
  for (let force = false; ; force = true) {
    const image = attachedImages().find((one) => one.path === path);
    if (image === undefined) return;
    if (Date.now() > end) {
      throw new Error(`could not detach the disk image ${path}`);
    }
    spawnSync("hdiutil", [
      "detach",
      ...(force ? ["-force"] : []),
      image.device,
    ]);
    Atomics.wait(pause, 0, 0, 100);
  }
}

/** Detaches every attached image whose file `picked` names. One that will not detach does not stop the rest. */
export function detachImages(picked: (path: string) => boolean): void {
  if (process.platform !== "darwin") return;
  for (const { path } of attachedImages()) {
    if (!picked(path)) continue;
    try {
      detachImageFile(path);
    } catch {}
  }
}

export function detachImage(mount: string): void {
  if (process.platform !== "darwin") return;
  const image = attachedImages().find((one) => one.mounts.includes(mount));
  if (image !== undefined) detachImageFile(image.path);
}

// Call it straight after the attach, while the mount point still names the image.
export function detachImageAtCleanup(mount: string): void {
  if (process.platform !== "darwin") return;
  const image = attachedImages().find((one) => one.mounts.includes(mount));
  if (image === undefined) {
    throw new Error(`no disk image is attached at ${mount}`);
  }
  onCleanup(() => {
    detachImageFile(image.path);
  });
}

// Goes by the child the fixture holds, whose process ID is not reused while the fixture has not seen it end.
export function stopChildAtCleanup(child: {
  pid?: number;
  exitCode: number | null;
  signalCode: NodeJS.Signals | null;
}): void {
  onCleanup(() => {
    if (child.pid === undefined) return;
    if (child.exitCode !== null || child.signalCode !== null) return;
    stopNow(child.pid);
  });
}

function stopNow(pid: number): void {
  if (!isRunning(pid)) return;
  try {
    process.kill(pid, "SIGTERM");
    if (waitUntilGone(pid, 5_000)) return;
    process.kill(pid, "SIGKILL");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
    return;
  }
  waitUntilGone(pid, 5_000);
}

export function isRunning(pid: number): boolean {
  try {
    process.kill(pid, 0);
  } catch {
    return false;
  }
  // An ended process not yet waited for is still listed, and is not running.
  const state = spawnSync("ps", ["-o", "stat=", "-p", String(pid)], {
    encoding: "utf8",
  }).stdout.trim();
  return state !== "" && !state.startsWith("Z");
}

function waitUntilGone(pid: number, budgetMs: number): boolean {
  const end = Date.now() + budgetMs;
  const pause = new Int32Array(new SharedArrayBuffer(4));
  while (isRunning(pid)) {
    if (Date.now() > end) return false;
    Atomics.wait(pause, 0, 0, 50);
  }
  return true;
}

function removeQuietly(): void {
  try {
    removeTempFolders();
  } catch {}
}

function install(): void {
  if (state.handlersInstalled) return;
  state.handlersInstalled = true;
  process.on("exit", removeQuietly);
  // A runner that handles a signal itself would never reach `exit` for a process being stopped, so the folders go at the signal; when nothing else listens, the signal ends the process as it would have.
  for (const [signal, number] of [
    ["SIGINT", 2],
    ["SIGTERM", 15],
    ["SIGHUP", 1],
  ] as const) {
    process.once(signal, () => {
      // Vitest tears the setups down after its own handler, and the last teardown checks the folders this would remove; exit removes them if that never comes.
      if (state.runList !== undefined && process.listenerCount(signal) > 0) {
        return;
      }
      removeQuietly();
      if (process.listenerCount(signal) === 0) process.exit(128 + number);
    });
  }
}
