import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

export type StopSignal = "SIGTERM" | "SIGINT" | "SIGKILL";

export const STOP_SIGNALS: readonly StopSignal[] = [
  "SIGTERM",
  "SIGINT",
  "SIGKILL",
];

export interface ServerExit {
  code: number | null;
  signal: NodeJS.Signals | null;
  ms: number;
}

export const STOP_GRACE_MS = 20_000;

export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export function groupOf(state: string): number {
  const pid = Number(readFileSync(join(state, "server.pid"), "utf8").trim());
  if (!Number.isInteger(pid) || pid <= 0) {
    throw new Error(`the pid file under ${state} names no process`);
  }
  return pid;
}

export function signalGroup(group: number, name: NodeJS.Signals): void {
  try {
    process.kill(-group, name);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
  }
}

export function groupAlive(group: number): boolean {
  try {
    process.kill(-group, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

export async function recordedGroupAlive(
  group: number,
  deadline = Date.now() + 5_000,
): Promise<boolean> {
  for (;;) {
    try {
      process.kill(-group, 0);
      return true;
    } catch (error) {
      const { code } = error as NodeJS.ErrnoException;
      if (code === "ESRCH") return false;
      if (code !== "EPERM") throw error;
      if (Date.now() >= deadline) return false;
    }
    await new Promise((resolveWait) => setTimeout(resolveWait, 25));
  }
}

export async function waitUntilGone(
  group: number,
  deadline: number,
  pollMs = 25,
): Promise<boolean> {
  while (groupAlive(group) && Date.now() < deadline) {
    await new Promise((resolveWait) => setTimeout(resolveWait, pollMs));
  }
  return !groupAlive(group);
}

export function readExit(
  state: string,
  signaledAt: number | undefined,
  killed: boolean,
): ServerExit {
  const file = join(state, "server.exit");
  if (!existsSync(file)) {
    if (!killed) {
      throw new Error(
        `the server under ${state} ended and left no exit record`,
      );
    }
    return {
      code: null,
      signal: "SIGKILL",
      ms: Date.now() - (signaledAt ?? Date.now()),
    };
  }
  const record = JSON.parse(readFileSync(file, "utf8")) as {
    code: number | null;
    signal: NodeJS.Signals | null;
    at: number;
  };
  return {
    code: record.code,
    signal: record.signal,
    ms: Math.max(0, record.at - (signaledAt ?? record.at)),
  };
}

/** The pid file stays, so the next boot finds the old group gone. */
export async function stopWithSignal(
  state: string,
  name: StopSignal,
  pollMs?: number,
): Promise<ServerExit> {
  const group = groupOf(state);
  const signaledAt = Date.now();
  signalGroup(group, name);
  let killed = name === "SIGKILL";
  if (!(await waitUntilGone(group, Date.now() + STOP_GRACE_MS, pollMs))) {
    signalGroup(group, "SIGKILL");
    killed = true;
    if (!(await waitUntilGone(group, Date.now() + STOP_GRACE_MS))) {
      throw new Error(`process group ${String(group)} survived SIGKILL`);
    }
  }
  return readExit(state, signaledAt, killed);
}
