/**
 * The process a booted server hangs from, so that how the server ended is kept when nothing is waiting for it.
 *
 * ```
 * node run-server.mjs <exit-file> <command> [args...]
 * ```
 *
 * A signal sent to the group reaches the server and not this process, which handles the signals fixtures send and does nothing with them. A `SIGKILL` takes this process too, so a killed server leaves no exit file.
 *
 * It also stops a server whose run was cancelled or whose worktree was removed before `down`: when the state directory or working directory is gone, or no request has reached the server for `CONFORMANCE_SERVER_IDLE_MS`.
 *
 * A request is a line with a `request_id` in stdout, not the log file's modification time, which also moves for the server's own background lines.
 */
import { spawn } from "node:child_process";
import {
  closeSync,
  existsSync,
  lstatSync,
  readFileSync,
  realpathSync,
  rmSync,
  fstatSync,
  openSync,
  readSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname } from "node:path";
import { tmpdir } from "node:os";

const [exitFile, command, ...args] = process.argv.slice(2);
if (exitFile === undefined || command === undefined) {
  console.error("usage: run-server.mjs <exit-file> <command> [args...]");
  process.exit(2);
}

for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) {
  process.on(signal, () => undefined);
}

const child = spawn(command, args, { stdio: "inherit" });
child.once("error", (error) => {
  console.error(`could not start ${command}: ${String(error)}`);
  process.exit(127);
});
function msSetting(name, fallback, { allowZero }) {
  const raw = process.env[name];
  if (raw === undefined || raw.trim() === "") return fallback;
  const value = Number(raw);
  if (Number.isSafeInteger(value) && (value > 0 || (allowZero && value === 0)))
    return value;
  console.error(
    `[run-server] ignoring ${name}=${raw}; using ${String(fallback)}`,
  );
  return fallback;
}

const WATCH_MS = msSetting("CONFORMANCE_SERVER_WATCH_MS", 30_000, {
  allowZero: false,
});
const IDLE_MS = msSetting("CONFORMANCE_SERVER_IDLE_MS", 30 * 60_000, {
  allowZero: true,
});
const KILL_AFTER_MS = 20_000;
const stateDir = dirname(exitFile);
const serverDir = process.cwd();
const logFile = `${stateDir}/server.log`;
let logOffset = existsSync(logFile) ? sizeOf(logFile) : 0;
let lastRequestAt = Date.now();
const controlDir = readControlDirectory();

// The folder `socketRoot` in src/utils/socket-root.ts made, which it has already checked.
function socketRoot() {
  const uid = process.getuid?.();
  return realpathSync(uid === undefined ? tmpdir() : `/tmp/marfa-${uid}`);
}

function readControlDirectory() {
  try {
    const directory = readFileSync(`${stateDir}/control-directory`, "utf8");
    if (
      dirname(directory) === socketRoot() &&
      /^c-[A-Za-z0-9]{6}$/.test(basename(directory))
    )
      return directory;
  } catch {}
  return undefined;
}

function removeControlDirectory() {
  if (controlDir === undefined) return;
  try {
    const stat = lstatSync(controlDir);
    if (
      stat.isDirectory() &&
      !stat.isSymbolicLink() &&
      stat.uid === process.getuid?.()
    )
      rmSync(controlDir, { recursive: true, force: true });
  } catch {}
}

function sizeOf(file) {
  const fd = openSync(file, "r");
  try {
    return fstatSync(fd).size;
  } finally {
    closeSync(fd);
  }
}

function noteRequests() {
  if (!existsSync(logFile)) return;
  const fd = openSync(logFile, "r");
  try {
    const size = fstatSync(fd).size;
    if (size < logOffset) logOffset = 0;
    if (size === logOffset) return;
    const buffer = Buffer.alloc(size - logOffset);
    const read = readSync(fd, buffer, 0, buffer.length, logOffset);
    logOffset += read;
    if (buffer.subarray(0, read).includes('"request_id"')) {
      lastRequestAt = Date.now();
    }
  } finally {
    closeSync(fd);
  }
}

function whyToStop() {
  if (!existsSync(stateDir)) return "its state directory is gone";
  if (!existsSync(serverDir)) return "its working directory is gone";
  noteRequests();
  if (IDLE_MS > 0 && Date.now() - lastRequestAt > IDLE_MS) {
    return `no request for ${String(IDLE_MS)} ms`;
  }
  return undefined;
}

function signalGroup(name) {
  try {
    process.kill(-process.pid, name);
  } catch {}
}

const watch = setInterval(() => {
  let reason;
  try {
    reason = whyToStop();
  } catch {
    reason = undefined;
  }
  if (reason === undefined) return;
  clearInterval(watch);
  console.error(`[run-server] stopping the server: ${reason}`);
  signalGroup("SIGTERM");
  setTimeout(() => signalGroup("SIGKILL"), KILL_AFTER_MS);
}, WATCH_MS);
watch.unref();

child.once("exit", (code, signal) => {
  clearInterval(watch);
  if (existsSync(stateDir))
    writeFileSync(exitFile, JSON.stringify({ code, signal, at: Date.now() }));
  removeControlDirectory();
  process.exit(code ?? 1);
});
